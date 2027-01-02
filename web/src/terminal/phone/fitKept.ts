// Which terminals this phone has fitted to itself: set by an accepted "Fit to phone", ended by "Release grid".
// While it holds, every column stays in view (`fitPhone.ts` has the rule). Kept in the browser's storage, since
// the phone may end the page while another app is in front. With it goes the view the fit was made in: the height
// is the one without the keyboard, and it holds for that width only (a turned phone has another).

import { useSyncExternalStore } from "react";

export const FIT_KEPT_KEY = "kb-term-phone-fit";
/** The terminals remembered; the one fitted longest ago goes first. */
export const FIT_KEPT_MAX = 50;

export interface KeptFit {
  width: number;
  height: number;
}
type Entry = [id: string, fit: KeptFit];

const isSize = (v: unknown): v is number => typeof v === "number" && v > 0;
function isEntry(e: unknown): e is Entry {
  if (!Array.isArray(e) || typeof e[0] !== "string" || typeof e[1] !== "object" || e[1] === null) return false;
  const fit = e[1] as Partial<KeptFit>;
  return isSize(fit.width) && isSize(fit.height);
}

const listeners = new Set<() => void>();
/** What holds without storage (private mode), and between two reads of it. */
let entries: Entry[] | null = null;

function load(): Entry[] {
  if (entries !== null) return entries;
  entries = [];
  try {
    const raw: unknown = JSON.parse(window.localStorage.getItem(FIT_KEPT_KEY) ?? "[]");
    if (Array.isArray(raw)) {
      entries = raw.filter(isEntry);
    }
  } catch {
    // unreadable: nothing is remembered
  }
  return entries;
}

function save(next: Entry[]): void {
  entries = next.slice(-FIT_KEPT_MAX);
  try {
    window.localStorage.setItem(FIT_KEPT_KEY, JSON.stringify(entries));
  } catch {
    // private mode: it holds until the page is loaded again
  }
  for (const l of [...listeners]) l();
}

/** The view at the last fit of this terminal, or null when this phone does not keep it fitted. */
export function keptFit(termId: string): KeptFit | null {
  return load().find(([id]) => id === termId)?.[1] ?? null;
}

export function keepFit(termId: string, fit: KeptFit): void {
  const was = keptFit(termId);
  if (termId === "" || !isSize(fit.width) || !isSize(fit.height)) return;
  if (was?.width === fit.width && was.height === fit.height) return;
  save([...load().filter(([id]) => id !== termId), [termId, { width: fit.width, height: fit.height }]]);
}

export function dropFit(termId: string): void {
  if (keptFit(termId) !== null) save(load().filter(([id]) => id !== termId));
}

function subscribe(cb: () => void): () => void {
  listeners.add(cb);
  return () => void listeners.delete(cb);
}

export function useKept(termId: string): KeptFit | null {
  return useSyncExternalStore(subscribe, () => keptFit(termId), () => null);
}

export function __resetFitKept(): void {
  entries = null;
}
