// WINDOWS: which terminals belong to a window that is about one project or one named group. Pure but for one memory:
// the last project of each terminal. The column, its keys, the list of terminals and the Terminals page all ask here,
// so that they agree; what is not inside is elsewhere (`outsideRows`), never by a second rule, and so no terminal is
// in neither.
//
// The rows themselves are never filtered where they are made (`useSwitchRows`): many places look one terminal up.

import type { StartsDoor } from "../starts/startsModel";
import type { Scope } from "./scopeHere";
import { UNPLACED_PROJECT, folderOf, type HubRow } from "./termHub";

const lastProjects = new Map<string, string>();

/** Remember where each terminal stands, for the day it does not answer and nobody can say its project. */
export function noteProjects(rows: readonly HubRow[]): void {
  for (const r of rows) if (r.project !== UNPLACED_PROJECT) lastProjects.set(r.term.id, r.project);
}

/**
 * The rows of `scope`, in the order given; without one the array itself.
 *
 * A project has every terminal of it, also those that stand in a named group: they keep that heading. A name that no
 * row has as its project can be the folder of a working copy, in an address from before the copies had a project. A
 * group has the terminals in it and those still drawn under it (`heldPlaces.ts`), all under its one heading, also the
 * only one in a group an agent made, which has no heading elsewhere.
 */
export function scopeRows(rows: HubRow[], scope: Scope | null, last: ReadonlyMap<string, string> = lastProjects): HubRow[] {
  if (scope === null) return rows;
  if ("group" in scope) {
    const id = scope.group;
    const mine = rows.filter((r) => r.group === id || r.placeId === id);
    // One that has left can still say the old name: those that are in it know better.
    const name = mine.find((r) => r.group === id)?.groupName ?? mine.find((r) => r.placeId === id)?.placeName ?? id;
    return mine.map((r) => (r.placeId === id && r.placeName === name ? r : { ...r, placeId: id, placeName: name }));
  }
  const { project } = scope;
  const its = (r: HubRow): boolean => r.project === project || (r.project === UNPLACED_PROJECT && last.get(r.term.id) === project);
  const mine = rows.filter(its);
  return mine.length > 0 ? mine : rows.filter((r) => folderOf(r) === project);
}

/** The running terminals `inside` leaves out. */
export function outsideRows(rows: readonly HubRow[], inside: readonly HubRow[]): HubRow[] {
  if (rows === inside) return [];
  const ids = new Set(inside.map((r) => r.term.id));
  return rows.filter((r) => r.run !== "ended" && !ids.has(r.term.id));
}

/** Of those elsewhere the ones that need the operator now: not a snoozed one, and not one that is on the page. */
export function elsewhereNeeds(
  outside: readonly HubRow[],
  snoozed: ReadonlyMap<string, unknown> | undefined,
  onPage: readonly (string | null)[],
): HubRow[] {
  return outside.filter((r) => r.tier === "needs" && snoozed?.has(r.term.session_id ?? "") !== true && !onPage.includes(r.term.id));
}

/**
 * What the launcher offers first. `from` is the terminal its button stood beside. In a project's window that is the
 * project, not that terminal, whose folder can be a copy. In a group's window it is the terminal when it is inside,
 * else the newest one inside. `inside` is `scopeRows` of the window.
 */
export function startsDoor(scope: Scope | null, inside: readonly HubRow[], from: string | null): StartsDoor | undefined {
  if (scope !== null && "project" in scope) return { project: scope.project };
  if (scope === null) return from === null ? undefined : { term: from };
  if (from !== null && inside.some((r) => r.term.id === from)) return { term: from };
  const newest = inside.reduce<HubRow | null>((best, r) => (best === null || r.term.started_unix > best.term.started_unix ? r : best), null);
  return newest === null ? undefined : { term: newest.term.id };
}
