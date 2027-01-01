// ELSEWHERE — the sessions that run in no terminal of kb: outside it, or as a helper inside one. Pure: no React, no
// clock, no fetching, and nothing of the terminal engine. The one predicate of the Terminals page, the "Go on" door
// and the menu's count.
//
// Where a session runs is the daemon's word (`place`), and the only one read here: it asks which program holds the
// session, so one that has been silent for days is in the list for as long as it runs. It is absent when the session
// does not run or the daemon does not know, and then it is in neither list: a row without a terminal does not say
// where it runs.

import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { TermRow } from "../../api/terms";
import type { Scope } from "./scopeHere";
import { runOfLive } from "./runState";
import { cwdProject, UNKNOWN_FACT, type HubFilter } from "./termHub";

/** What is read of a terminal: the session it is, or was, bound to. */
export type TermSession = Pick<TermRow, "session_id">;

const ORDER = ["needs", "working", "stalled", "idle"] as const;

/** Who asks first, then the ones at work, then the newest. The same order on every read. */
export function orderLive(rows: readonly LiveStatusRow[]): LiveStatusRow[] {
  return [...rows].sort((a, b) => {
    const run = ORDER.indexOf(runOfLive(a)) - ORDER.indexOf(runOfLive(b));
    if (run !== 0) return run;
    if (a.since_unix !== b.since_unix) return b.since_unix - a.since_unix;
    return a.session_id < b.session_id ? -1 : a.session_id > b.session_id ? 1 : 0;
  });
}

function placed(live: readonly LiveStatusRow[], terms: readonly TermSession[], place: "outside" | "inside"): LiveStatusRow[] {
  // An ended terminal's session too: its row says how it goes on.
  const own = new Set(terms.map((t) => t.session_id));
  return orderLive(live.filter((r) => r.place === place && !own.has(r.session_id)));
}

/** The sessions that run outside kb and are on no terminal's row. */
export const elsewhereRows = (live: readonly LiveStatusRow[], terms: readonly TermSession[]): LiveStatusRow[] =>
  placed(live, terms, "outside");

/** The sessions an agent started inside one of kb's terminals. Which one is not known. */
export const helperRows = (live: readonly LiveStatusRow[], terms: readonly TermSession[]): LiveStatusRow[] =>
  placed(live, terms, "inside");

/** Where a session runs when no terminal of kb is its own. */
export type BusyPlace = "outside" | "inside";

/** What to know before a second copy of a session is started. */
export const SECOND_COPY = "Two copies of one session could then work at the same time.";

/** Why a start is refused while the session runs: the daemon says the same (`terminal/holders.rs`). */
export const stillRuns = (where: BusyPlace): string =>
  where === "outside" ? "It still runs outside kb. End it there first." : "It still runs in one of your terminals. End it there first.";

/** The short words in the place of "Go on". */
export const busyLabel = (where: BusyPlace): string => (where === "outside" ? "running outside kb" : "running inside a terminal");

/** By session id. */
export function busyPlaces(live: readonly LiveStatusRow[], terms: readonly TermSession[]): ReadonlyMap<string, BusyPlace> {
  const out = new Map<string, BusyPlace>();
  for (const r of elsewhereRows(live, terms)) out.set(r.session_id, "outside");
  for (const r of helperRows(live, terms)) out.set(r.session_id, "inside");
  return out;
}

/** How many of both kinds wait for the operator. A snoozed one does not count until it wakes. */
export function blockedElsewhereCount(
  live: readonly LiveStatusRow[],
  terms: readonly TermSession[],
  snoozed?: ReadonlyMap<string, unknown>,
): number {
  return [...elsewhereRows(live, terms), ...helperRows(live, terms)].filter(
    (r) => r.blocked && !snoozed?.has(r.session_id),
  ).length;
}

const text = (v: unknown): string | null => (typeof v === "string" && v.trim() !== "" ? v.trim() : null);

/** The name of the row: the daemon's, else the title, else the start of the id. */
export function liveName(row: LiveStatusRow): string {
  return text(row.name) ?? text(row.title) ?? row.session_id.slice(0, 8);
}

/** The project of the row as the Terminals page names one, or null when neither it nor a folder is known. */
export function liveProject(row: LiveStatusRow): string | null {
  const folder = cwdProject(row.cwd);
  return text(row.project) ?? (folder === UNKNOWN_FACT ? null : folder);
}

/**
 * What the Terminals page shows of these rows, by its filters and by what its window is about. The project can be named
 * by its folder, as a terminal's can. No session outside kb is in a named group, so a group's window has none of them.
 */
export function filterLive(rows: readonly LiveStatusRow[], f: HubFilter, scope: Scope | null = null): LiveStatusRow[] {
  if (scope !== null && "group" in scope) return [];
  return rows.filter(
    (r) =>
      (scope === null || liveProject(r) === scope.project || cwdProject(r.cwd) === scope.project) &&
      (f.harness === null || r.harness === f.harness) &&
      (!f.needs || runOfLive(r) === "needs"),
  );
}
