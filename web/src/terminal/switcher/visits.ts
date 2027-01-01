// KEYJUMP: the terminal this browser tab showed before the one it shows now. The page of a terminal says which one
// that is (`noteVisit`), with two on the page the active one; the list of terminals chooses the earlier one when it
// opens, so that its key and Enter go back and forth between two.
//
// Only that one is kept: what came before it is no answer to "the one I was in before". `sessionStorage` is the
// tab's own and outlives a reload; without it the memory of the page does.
//
// WINDOWS: a window of one project or group also knows its last terminal, for an address that names none
// (`hub/useOpenLast.ts`). It is this tab's; the copy in `localStorage` is a hint for a tab that has none yet, as after
// a restart of the browser, and decides nothing about a tab that is open. By the choice's key (`hub/scopeHere.ts`).

const KEY = "kb.term.visits";
const LAST_KEY = "kb.term.last";
const SEEN_KEY = "kb.term.seen";
/** How many choices are remembered. */
const CHOICES = 20;

/** The newest first, at most two. */
let visits: readonly string[] | null = null;

function read(): readonly string[] {
  if (visits !== null) return visits;
  try {
    const raw: unknown = JSON.parse(window.sessionStorage.getItem(KEY) ?? "[]");
    visits = Array.isArray(raw) ? raw.filter((x): x is string => typeof x === "string").slice(0, 2) : [];
  } catch {
    visits = [];
  }
  return visits;
}

/** Terminal `id` is the one on screen. */
export function noteVisit(id: string): void {
  const now = read();
  if (now[0] === id) return;
  visits = [id, ...now.filter((x) => x !== id)].slice(0, 2);
  try {
    window.sessionStorage.setItem(KEY, JSON.stringify(visits));
  } catch {
    // The memory of the page is what is left.
  }
}

/** The terminal shown before `currentId`; before now, on a page that shows none (null). Null when there was none. */
export function visitedBefore(currentId: string | null): string | null {
  return read().find((x) => x !== currentId) ?? null;
}

/** The choices and their last terminals, the newest first. */
type Lasts = readonly (readonly [string, string])[];

function readLasts(from: "sessionStorage" | "localStorage"): Lasts {
  try {
    const raw: unknown = JSON.parse(window[from].getItem(LAST_KEY) ?? "[]");
    return Array.isArray(raw)
      ? raw.filter((x): x is [string, string] => Array.isArray(x) && typeof x[0] === "string" && typeof x[1] === "string").slice(0, CHOICES)
      : [];
  } catch {
    return [];
  }
}

/** Terminal `id` is on screen in the window of `choice`, and belongs to it. */
export function noteLast(choice: string, id: string): void {
  for (const at of ["sessionStorage", "localStorage"] as const) {
    const now = readLasts(at);
    if (now[0]?.[0] === choice && now[0][1] === id) continue;
    try {
      window[at].setItem(LAST_KEY, JSON.stringify([[choice, id], ...now.filter(([c]) => c !== choice)].slice(0, CHOICES)));
    } catch {
      // The page shows its list then.
    }
  }
}

/** The terminal that was open last in a window of `choice`: this tab's own, else the newest of any. */
export function lastOf(choice: string): string | null {
  for (const at of ["sessionStorage", "localStorage"] as const) {
    const hit = readLasts(at).find(([c]) => c === choice);
    if (hit !== undefined) return hit[1];
  }
  return null;
}

/** The choices that this tab has shown. */
let shown: Set<string> | null = null;

function readSeen(): Set<string> {
  if (shown !== null) return shown;
  try {
    const raw: unknown = JSON.parse(window.sessionStorage.getItem(SEEN_KEY) ?? "[]");
    shown = new Set(Array.isArray(raw) ? raw.filter((x): x is string => typeof x === "string") : []);
  } catch {
    shown = new Set();
  }
  return shown;
}

export const seen = (choice: string): boolean => readSeen().has(choice);

export function noteSeen(choice: string): void {
  if (seen(choice)) return;
  readSeen().add(choice);
  try {
    window.sessionStorage.setItem(SEEN_KEY, JSON.stringify([...readSeen()]));
  } catch {
    // The memory of the page is what is left.
  }
}

/** Test seam: `forget` clears the tab's storage too, else only what the page remembers (a reload). */
export function resetVisitsForTest(forget = true): void {
  visits = null;
  shown = null;
  if (!forget) return;
  for (const k of [KEY, LAST_KEY, SEEN_KEY]) window.sessionStorage.removeItem(k);
  window.localStorage.removeItem(LAST_KEY);
}
