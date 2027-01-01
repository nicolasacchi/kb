// Two terminals side by side on `/terminals/<left>?beside=<right>`: what the address means, which of the
// two is the active one, and what each gesture makes of the pair. Pure: no React, no DOM, no storage.

import { openTermParam } from "../../lib/termId";
import type { Scope } from "../hub/scopeHere";
import { buildHubUrl } from "../hub/termHub";

export const BESIDE_PARAM = "beside";

/** Left to right: one terminal, or two different ones. */
export type PaneIds = readonly [string] | readonly [string, string];

/** Why an address that names two terminals shows one. */
export type SplitProblem = "same" | "missing";

export const PROBLEM_TEXT: Readonly<Record<SplitProblem, string>> = {
  same: "This link names the same terminal twice, so it is open once.",
  missing: "The other terminal was not found. It may have ended.",
};

/** `scope`: what the window is about from there on; not given, it stays what it is. */
export function splitUrl(ids: PaneIds, scope?: Scope | null): string {
  const url = buildHubUrl({ id: ids[0], scope });
  return ids.length === 2 ? `${url}${url.includes("?") ? "&" : "?"}${BESIDE_PARAM}=${ids[1]}` : url;
}

/**
 * The panes of an address. `exists` says whether an id has a terminal. Null: neither side has one. A side
 * that cannot be shown leaves the other one alone on the page, with the reason.
 */
export function panesOf(
  left: string | null,
  search: string,
  exists: (id: string) => boolean,
): { ids: PaneIds; problem: SplitProblem | null } | null {
  const raw = new URLSearchParams(search).get(BESIDE_PARAM);
  const shown = (id: string | null): id is string => id !== null && exists(id);
  if (raw === null) return shown(left) ? { ids: [left], problem: null } : null;
  const right = openTermParam(raw);
  if (!shown(left)) return shown(right) ? { ids: [right], problem: "missing" } : null;
  if (right === left) return { ids: [left], problem: "same" };
  return shown(right) ? { ids: [left, right], problem: null } : { ids: [left], problem: "missing" };
}

/** Which pane the page follows, and the side it stands on. */
export interface ActivePane {
  readonly id: string;
  readonly side: 0 | 1;
}

/**
 * The active pane of `ids`, given the one before: the same terminal wherever it stands now, else the one
 * that took its side (a terminal opened from the list replaces the active one), else the one that is left.
 */
export function activePane(prev: ActivePane | null, ids: PaneIds): ActivePane {
  if (ids.length === 1 || prev === null) return { id: ids[0], side: 0 };
  if (ids[0] === prev.id) return { id: ids[0], side: 0 };
  if (ids[1] === prev.id || prev.side === 1) return { id: ids[1], side: 1 };
  return { id: ids[0], side: 0 };
}

/** `id` takes the place of `from`. The other pane stays where it is. */
export function replacePane(ids: PaneIds, from: string, id: string): PaneIds {
  if (ids.length === 1) return [id];
  return ids[1] === from ? [ids[0], id] : [id, ids[1]];
}

/** `id` opens beside `active`: on the right of a terminal that is alone, else in the place of the other pane. */
export function besidePane(ids: PaneIds, active: string, id: string): PaneIds {
  if (ids.length === 1) return [ids[0], id];
  return ids[0] === active ? [ids[0], id] : [id, ids[1]];
}

export function swapPanes(ids: PaneIds): PaneIds {
  return ids.length === 2 ? [ids[1], ids[0]] : ids;
}

/** The pane that stays when `id` goes; null when `id` is not one of two. */
export function otherPane(ids: PaneIds, id: string): string | null {
  if (ids.length === 1) return null;
  if (ids[0] === id) return ids[1];
  return ids[1] === id ? ids[0] : null;
}

/**
 * The order the panes are mounted in. A pane that stays is never moved in the document (a moved element
 * loses its scroll place and its keyboard focus, and its frames load again), so two panes that change
 * sides keep their order here and only trade their columns. Any other change follows the sides.
 */
export function mountOrder(prev: readonly string[], ids: PaneIds): readonly string[] {
  if (ids.length === 2 && prev.length === 2 && ids.every((id) => prev.includes(id))) return prev;
  return ids;
}

/** The left pane's share of the two, in percent. */
export const EQUAL_SHARE = 50;
/** One press of an arrow key. The stops are its multiples, so equal halves are one of them. */
export const SHARE_STEP = 2;

/** The least and the most the left pane may have in a box this wide; both are the half when two minimums do not fit. */
export function shareRange(width: number, minPane: number): { min: number; max: number } {
  if (!(width > 0)) return { min: 0, max: 100 };
  const min = Math.min(EQUAL_SHARE, Math.ceil((minPane / width) * 100));
  return { min, max: 100 - min };
}

export function clampShare(share: number, range: { min: number; max: number }): number {
  return Math.min(range.max, Math.max(range.min, share));
}

/** What a key on the divider asks for; null for a key that is not the divider's. */
export function shareForKey(key: string, share: number, range: { min: number; max: number }): number | null {
  switch (key) {
    case "ArrowLeft":
      return clampShare((Math.ceil(share / SHARE_STEP) - 1) * SHARE_STEP, range);
    case "ArrowRight":
      return clampShare((Math.floor(share / SHARE_STEP) + 1) * SHARE_STEP, range);
    case "Home":
      return range.min;
    case "End":
      return range.max;
    default:
      return null;
  }
}
