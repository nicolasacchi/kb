// "Single-key shortcuts": the browser-local switch for every shortcut that is
// one plain character (WCAG 2.1.4), and the one place that enforces it.
//
// The app's shortcuts listen on `document` or `window` in the bubble phase; a
// focused widget handles its keys on its own element. So, while the switch is
// off, a listener on <html>, the last node below both, stops a plain character
// there: every widget has had it by then, no shortcut gets it, and the order in
// which the shortcuts were registered does not matter. The default action (a
// character typed in a field, Space scrolling the page) is left alone.
//
// Same store shape as `terminal/commands/palette/paletteChord.ts`: live in this
// tab, the `storage` event for the others, and a missing or throwing storage
// costs only the memory.

import { useCallback, useEffect, useSyncExternalStore } from "react";
import { isSingleKey } from "./keymap";

/** localStorage key: "off" = off, absent or anything else = on. */
export const SINGLE_KEYS_KEY = "kb:single-keys";

function storage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

function readStored(): boolean {
  try {
    return storage()?.getItem(SINGLE_KEYS_KEY) !== "off";
  } catch {
    return true;
  }
}

/** Storage did not take the value: the in-memory copy is the only one. */
let memory: boolean | null = null;
const subs = new Set<() => void>();
let listening = false;

function notify(): void {
  for (const s of [...subs]) s();
}

function onStorage(e: StorageEvent): void {
  if (e.key !== null && e.key !== SINGLE_KEYS_KEY) return;
  memory = null;
  notify();
}

/** Whether single-key shortcuts are on (non-reactive). */
export function getSingleKeys(): boolean {
  return memory ?? readStored();
}

/** Turn them on or off: remembered when storage allows, live either way. */
export function setSingleKeys(on: boolean): void {
  memory = null;
  try {
    const s = storage();
    if (s === null) memory = on;
    else if (on) s.removeItem(SINGLE_KEYS_KEY);
    else s.setItem(SINGLE_KEYS_KEY, "off");
  } catch {
    memory = on;
  }
  notify();
}

function subscribe(cb: () => void): () => void {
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

/** The live value. */
export function useSingleKeys(): boolean {
  return useSyncExternalStore(subscribe, getSingleKeys, () => true);
}

/** `[on, set]` for the Settings checkbox. */
export function useSingleKeysPref(): [boolean, (on: boolean) => void] {
  const on = useSingleKeys();
  const set = useCallback((v: boolean) => setSingleKeys(v), []);
  return [on, set];
}

function stopSingleKey(e: KeyboardEvent): void {
  if (isSingleKey(e)) e.stopPropagation();
}

/** The gate described above. Mounted once, by HotkeyRoot; no listener while the switch is on. */
export function useSingleKeyGate(): void {
  const on = useSingleKeys();
  useEffect(() => {
    if (on) return;
    const html = document.documentElement;
    html.addEventListener("keydown", stopSingleKey);
    return () => html.removeEventListener("keydown", stopSingleKey);
  }, [on]);
}

/** Test seam: forget the in-memory copy. */
export function resetSingleKeysForTest(): void {
  memory = null;
}
