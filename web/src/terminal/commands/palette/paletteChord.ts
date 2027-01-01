// CMDKEYS: the desktop palette chord as a browser-local preference.
//
// The chord is a CLOSED set of Alt chords the pane and the app do not need,
// plus `off`. A harness receives Alt+<key> as ESC-<key> (Meta-<key>), so every
// member is a key neither claude nor omp is known to bind, and the set
// excludes the app's own switcher chords (Alt+Arrow*, Alt+N), Alt+Enter,
// Alt+digits and the readline word keys (B F D U L C T Y . Backspace).
// Matching is on `event.code` (macOS Option dead keys) with Alt alone.
//
// Same shape as `phone/phoneDirectPref.ts`: a live store (`useSyncExternalStore`),
// the `storage` event for other tabs, a throwing or missing storage costs only
// the memory, and an unknown stored value reads as the default.

import { useCallback, useSyncExternalStore } from "react";

export const PALETTE_CHORD_KEY = "kb.term.paletteChord";
export const PALETTE_CHORDS = ["alt+k", "alt+j", "alt+p", "alt+/", "alt+;", "off"] as const;
export type PaletteChord = (typeof PALETTE_CHORDS)[number];
export const DEFAULT_PALETTE_CHORD: PaletteChord = "alt+k";

/** The physical key (`KeyboardEvent.code`) of each chord. */
const CODE_OF: Record<Exclude<PaletteChord, "off">, string> = {
  "alt+k": "KeyK",
  "alt+j": "KeyJ",
  "alt+p": "KeyP",
  "alt+/": "Slash",
  "alt+;": "Semicolon",
};

const LABELS: Record<PaletteChord, string> = {
  "alt+k": "Alt+K",
  "alt+j": "Alt+J",
  "alt+p": "Alt+P",
  "alt+/": "Alt+/",
  "alt+;": "Alt+;",
  off: "Off",
};

export function isPaletteChord(v: unknown): v is PaletteChord {
  return typeof v === "string" && (PALETTE_CHORDS as readonly string[]).includes(v);
}

/** "Alt+K", "Off". */
export function paletteChordLabel(c: PaletteChord): string {
  return LABELS[c];
}

/** The `event.code` this chord matches, or null for `off`. */
export function paletteChordCode(c: PaletteChord): string | null {
  return c === "off" ? null : CODE_OF[c];
}

export interface ChordKeyEvent {
  code: string;
  altKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  isComposing?: boolean;
}

/** Alt alone (no Ctrl, Meta or Shift, not composing) on the chord's physical key; never for `off`. */
export function matchesChord(e: ChordKeyEvent, c: PaletteChord): boolean {
  const code = paletteChordCode(c);
  if (code === null) return false;
  return e.code === code && e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey && e.isComposing !== true;
}

function storage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

function readStored(): PaletteChord {
  try {
    const raw = storage()?.getItem(PALETTE_CHORD_KEY) ?? null;
    return isPaletteChord(raw) ? raw : DEFAULT_PALETTE_CHORD;
  } catch {
    return DEFAULT_PALETTE_CHORD;
  }
}

/** Storage did not take the value: the in-memory copy is the only one. */
let memory: PaletteChord | null = null;
const subs = new Set<() => void>();
let listening = false;

function notify(): void {
  for (const s of [...subs]) s();
}

function onStorage(e: StorageEvent): void {
  if (e.key !== null && e.key !== PALETTE_CHORD_KEY) return;
  memory = null;
  notify();
}

/** The current chord (non-reactive). */
export function getPaletteChord(): PaletteChord {
  return memory ?? readStored();
}

/** Choose a chord: remembered when storage allows, live either way. */
export function setPaletteChord(c: PaletteChord): void {
  const next = isPaletteChord(c) ? c : DEFAULT_PALETTE_CHORD;
  memory = null;
  try {
    const s = storage();
    if (s === null) memory = next;
    else if (next === DEFAULT_PALETTE_CHORD) s.removeItem(PALETTE_CHORD_KEY);
    else s.setItem(PALETTE_CHORD_KEY, next);
  } catch {
    memory = next;
  }
  notify();
}

/** `cb` runs after every change, in this tab or another. Returns what ends that. */
export function subscribePaletteChord(cb: () => void): () => void {
  subs.add(cb);
  if (!listening && typeof window !== "undefined") {
    window.addEventListener("storage", onStorage);
    listening = true;
  }
  return () => {
    subs.delete(cb);
    if (subs.size === 0 && listening && typeof window !== "undefined") {
      window.removeEventListener("storage", onStorage);
      listening = false;
    }
  };
}

/** The live chord. */
export function usePaletteChord(): PaletteChord {
  return useSyncExternalStore(subscribePaletteChord, getPaletteChord, () => DEFAULT_PALETTE_CHORD);
}

/** `[chord, set]` for the Settings select. */
export function usePaletteChordPref(): [PaletteChord, (c: PaletteChord) => void] {
  const c = usePaletteChord();
  const set = useCallback((v: PaletteChord) => setPaletteChord(v), []);
  return [c, set];
}

/** Test seam: forget the in-memory copy. */
export function resetPaletteChordForTest(): void {
  memory = null;
}
