// KEYJUMP: the key that opens the list of terminals (`TermSwitcher.tsx`), as a browser-local preference.
//
// It is one of the same closed set as the command palette's key (`paletteChord.ts`), matched the same way: on the
// physical key, with Alt alone. The default is Alt+J: neither Claude Code nor omp binds it (omp binds Alt with most
// of the other letters), and it is not one of the app's own Alt keys.
//
// The two keys are never the same. The palette was here first and keeps its key. When that is the one wanted for the
// list, the list takes the first of `ORDER` that is free, and it goes back to the wanted one as soon as the palette
// leaves it. Settings offers neither of them the key of the other.

import { useCallback, useSyncExternalStore } from "react";
import {
  DEFAULT_PALETTE_CHORD,
  getPaletteChord,
  isPaletteChord,
  matchesChord,
  paletteChordLabel,
  subscribePaletteChord,
  type ChordKeyEvent,
  type PaletteChord,
} from "../commands/palette/paletteChord";

export const JUMP_CHORD_KEY = "kb.term.jumpChord";
export const DEFAULT_JUMP_CHORD: PaletteChord = "alt+j";

/** Which key the list takes when the palette has the wanted one: the ones the agents leave alone come first. */
const ORDER: readonly PaletteChord[] = ["alt+j", "alt+;", "alt+/", "alt+p", "alt+k"];

/** The key the list has, when `wish` is wanted and the palette has `palette`. */
export function jumpChordFor(wish: PaletteChord, palette: PaletteChord): PaletteChord {
  if (wish === "off" || wish !== palette) return wish;
  return ORDER.find((c) => c !== palette) ?? "off";
}

/** Storage did not take the value: the in-memory copy is the only one. */
let memory: PaletteChord | null = null;
const subs = new Set<() => void>();
let listening = false;

function notify(): void {
  for (const s of [...subs]) s();
}

function onStorage(e: StorageEvent): void {
  if (e.key !== null && e.key !== JUMP_CHORD_KEY) return;
  memory = null;
  notify();
}

/** The key that was chosen, or the default. The palette may have it. */
export function getJumpWish(): PaletteChord {
  if (memory !== null) return memory;
  try {
    const raw = window.localStorage.getItem(JUMP_CHORD_KEY);
    return isPaletteChord(raw) ? raw : DEFAULT_JUMP_CHORD;
  } catch {
    return DEFAULT_JUMP_CHORD;
  }
}

/** The key the list has now. */
export function getJumpChord(): PaletteChord {
  return jumpChordFor(getJumpWish(), getPaletteChord());
}

/** Choose the list's key. False, and nothing changes, for the one the palette has. */
export function setJumpChord(c: PaletteChord): boolean {
  if (c !== "off" && c === getPaletteChord()) return false;
  memory = null;
  try {
    if (c === DEFAULT_JUMP_CHORD) window.localStorage.removeItem(JUMP_CHORD_KEY);
    else window.localStorage.setItem(JUMP_CHORD_KEY, c);
  } catch {
    memory = c;
  }
  notify();
  return true;
}

/** Whether the palette may take `c`: not the key the list has because it was chosen (or is the default). */
export function paletteMayTake(c: PaletteChord, palette: PaletteChord, wish: PaletteChord): boolean {
  return c === "off" || c === palette || c !== wish;
}

function subscribe(cb: () => void): () => void {
  subs.add(cb);
  if (!listening) {
    window.addEventListener("storage", onStorage);
    listening = true;
  }
  const endPalette = subscribePaletteChord(cb);
  return () => {
    endPalette();
    subs.delete(cb);
    if (subs.size === 0 && listening) {
      window.removeEventListener("storage", onStorage);
      listening = false;
    }
  };
}

/** The live key. */
export function useJumpChord(): PaletteChord {
  return useSyncExternalStore(subscribe, getJumpChord, () => jumpChordFor(DEFAULT_JUMP_CHORD, DEFAULT_PALETTE_CHORD));
}

/** For the Settings select: the key the list has, the one that was wanted, and the setter. */
export function useJumpChordPref(): { chord: PaletteChord; wish: PaletteChord; set: (c: PaletteChord) => void } {
  const chord = useJumpChord();
  const wish = useSyncExternalStore(subscribe, getJumpWish, () => DEFAULT_JUMP_CHORD);
  const set = useCallback((c: PaletteChord): void => void setJumpChord(c), []);
  return { chord, wish, set };
}

export function isJumpKey(e: ChordKeyEvent): boolean {
  return matchesChord(e, getJumpChord());
}

/** "Alt+J", or null while the key is off. */
export function jumpChordText(c: PaletteChord): string | null {
  return c === "off" ? null : paletteChordLabel(c);
}

// The size of the left column (`hub/HubFrame.tsx`) has the list's key with Shift added, so there is one key to know.
// Not with Alt+P: omp binds Alt+Shift+P. Alt+Shift+J is free in omp and Claude Code.

const hasSizeKey = (c: PaletteChord): boolean => c !== "off" && c !== "alt+p";

/** "Alt+Shift+J", or null while there is none. */
export function sizeKeyText(c: PaletteChord): string | null {
  return hasSizeKey(c) ? paletteChordLabel(c).replace("Alt+", "Alt+Shift+") : null;
}

export function isSizeKey(e: ChordKeyEvent): boolean {
  const c = getJumpChord();
  if (!hasSizeKey(c) || !e.shiftKey) return false;
  const { code, altKey, ctrlKey, metaKey, isComposing } = e;
  return matchesChord({ code, altKey, ctrlKey, metaKey, isComposing, shiftKey: false }, c);
}

/** Test seam: forget the in-memory copy. */
export function resetJumpChordForTest(): void {
  memory = null;
}
