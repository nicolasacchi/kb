// HUBCORE — browser-local terminal labels, pins and remembered names.
//
// Terminal ids are runner-ephemeral, so nothing here roams or reaches the
// daemon. Every store is bounded (MAX_PREFS, oldest-inserted evicted), keyed
// by ids that pass the id grammar, and every storage failure (private mode,
// quota, corrupt JSON) degrades to "no prefs" instead of throwing. Labels and
// names are stored as ordered pair lists because an object would reorder
// integer-like ids and break oldest-first eviction. Every successful write
// raises PREFS_EVENT on the window so open surfaces re-read (useTermPrefs.ts).

import { MAX_TITLE_CHARS, stripTitleNoise, type AutoNameEntry } from "./autoName";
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

const ID_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;
// eslint-disable-next-line no-control-regex
const CONTROL_RE = /[\u0000-\u001f\u007f-\u009f]/g;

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

function writeJson(store: StorageLike | null, key: string, value: unknown[]): void {
  if (store === null) return;
  try {
    if (value.length === 0) store.removeItem(key);
    else store.setItem(key, JSON.stringify(value));
  } catch {
    // quota / private mode: prefs are a convenience, never an error.
    return;
  }
  if (typeof window !== "undefined") window.dispatchEvent(new Event(PREFS_EVENT));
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
    if (name === "" && osc === "") continue;
    seen.add(id);
    const entry: AutoNameEntry = { name, source: o.source, at: o.at };
    if (osc !== "") entry.osc = osc;
    out.push([id, entry]);
  }
  return out.slice(-MAX_PREFS);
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
 * Remember the title a terminal's program set (OSC 0/2) as the row's `osc`.
 * The title is stored without its leading status glyph, so a spinner frame is
 * not a change and writes nothing; an empty title clears `osc`.
 */
export function rememberOscTitle(
  id: string,
  title: string,
  store: StorageLike | null = defaultStore(),
): void {
  if (typeof id !== "string" || !ID_RE.test(id)) return;
  const osc = typeof title === "string" ? cleanText(stripTitleNoise(title), MAX_OSC_CHARS) : "";
  const names = readNames(store);
  const i = names.findIndex(([k]) => k === id);
  const cur: AutoNameEntry | undefined = names[i]?.[1];
  if ((cur?.osc ?? "") === osc) return;
  if (cur === undefined) names.push([id, { name: "", source: "osc", osc, at: Date.now() }]);
  else if (osc !== "") names[i] = [id, { ...cur, osc }];
  else if (cur.name === "") names.splice(i, 1);
  else names[i] = [id, { name: cur.name, source: cur.source, at: cur.at }];
  writeJson(store, NAMES_KEY, names.slice(-MAX_PREFS));
}

/**
 * Remember the automatic name each row carries now (rows named by the native,
 * osc or derived rung; a label, a remembered name or a fallback is not a new
 * fact). An entry keeps its `osc` and its place in the eviction order. At most
 * one storage write per call, and none when nothing changed. Past MAX_PREFS
 * the oldest entry of a row NOT in this call goes first, and a new name that
 * still does not fit is not stored, so the same rows always settle on the same
 * store (a caller that re-runs on PREFS_EVENT cannot loop).
 */
export function rememberNames(
  rows: readonly { id: string; title: string; source: TitleSource }[],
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
    if (old !== undefined && old.name === name && old.source === r.source) continue;
    const entry: AutoNameEntry =
      old?.osc !== undefined
        ? { name, source: r.source, osc: old.osc, at: now }
        : { name, source: r.source, at: now };
    if (i === undefined) {
      index.set(r.id, next.length);
      next.push([r.id, entry]);
    } else {
      next[i] = [r.id, entry];
    }
  }
  let over = next.length - MAX_PREFS;
  const kept: NamePair[] = [];
  for (const p of next) {
    if (over > 0 && !inCall.has(p[0])) over -= 1;
    else if (kept.length < MAX_PREFS) kept.push(p);
  }
  // Untouched entries keep their identity, so this is "did anything change".
  if (kept.length === cur.length && kept.every((p, i) => p === cur[i])) return;
  writeJson(store, NAMES_KEY, kept);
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
  if (keptNames.length !== names.length) writeJson(store, NAMES_KEY, keptNames);
}
