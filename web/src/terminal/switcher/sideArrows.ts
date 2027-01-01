// SIDEARROWS: Alt+Right goes to the terminal that needs the operator (the target of Alt+N), Alt+Left to the one seen
// before (`visits.ts`), from wherever the keyboard is on the page of a terminal. `TermSwitcher.tsx` acts on them.
//
// They cost the program its own Alt+Left / Alt+Right, one word back or forward in a line. So there is one switch, a
// preference of this browser, on by default; off, both keys are the program's again. Alt+B and Alt+F, which kb takes
// nowhere, are the same two keys to readline, zsh, Claude Code and omp (omp's list of models included).
//
// The `?` sheet reads this on every page of kb: what only the page of a terminal needs is in `sideArrowsPage.ts`.

import { useCallback, useSyncExternalStore } from "react";
import type { ChordEvent } from "./switcherKeys";

export const SIDE_ARROWS_KEY = "kb.term.sideArrows";

/** Storage did not take the value: the in-memory copy is the only one. */
let memory: boolean | null = null;
const subs = new Set<() => void>();

function notify(): void {
  for (const s of [...subs]) s();
}

function onStorage(e: StorageEvent): void {
  if (e.key !== null && e.key !== SIDE_ARROWS_KEY) return;
  memory = null;
  notify();
}

export function sideArrowsOn(): boolean {
  if (memory !== null) return memory;
  try {
    return window.localStorage.getItem(SIDE_ARROWS_KEY) !== "0";
  } catch {
    return true;
  }
}

export function setSideArrows(on: boolean): void {
  memory = null;
  try {
    if (on) window.localStorage.removeItem(SIDE_ARROWS_KEY);
    else window.localStorage.setItem(SIDE_ARROWS_KEY, "0");
  } catch {
    memory = on;
  }
  notify();
}

function subscribe(cb: () => void): () => void {
  if (subs.size === 0) window.addEventListener("storage", onStorage);
  subs.add(cb);
  return () => {
    subs.delete(cb);
    if (subs.size === 0) window.removeEventListener("storage", onStorage);
  };
}

/** The live switch. */
export function useSideArrows(): boolean {
  return useSyncExternalStore(subscribe, sideArrowsOn, () => true);
}

/** For Settings: the switch and its setter. */
export function useSideArrowsPref(): [boolean, (on: boolean) => void] {
  return [useSideArrows(), useCallback((on: boolean) => setSideArrows(on), [])];
}

/** Where the key goes: `needs` (Alt+Right), `back` (Alt+Left). Null for any other key, and for both while the switch is off. */
export function sideArrowOf(e: ChordEvent): "needs" | "back" | null {
  if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || e.isComposing === true) return null;
  const to = e.code === "ArrowRight" ? "needs" : e.code === "ArrowLeft" ? "back" : null;
  return to !== null && sideArrowsOn() ? to : null;
}

/** Test seam: forget the in-memory copy. */
export function resetSideArrowsForTest(): void {
  memory = null;
}
