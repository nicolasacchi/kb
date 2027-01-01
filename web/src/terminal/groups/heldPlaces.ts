// Nothing jumps: the heading each terminal is drawn under stays the same while the operator looks at the list.
//
// An agent that joins a group, a session that inherits one and a move in another tab all change where a terminal
// belongs, not where it is drawn. It goes to its new heading when the Terminals page is opened again, when
// another terminal is opened, or when this tab is shown again (`releasePlaces`). A move made in this tab shows at
// once (`followNow`), and a terminal that was not in the list before is never held.
//
// One store for every surface that lists terminals, so they never disagree. In memory only.

import { useLayoutEffect, useRef, useSyncExternalStore } from "react";
import type { HubRow } from "../hub/termHub";

interface Spot {
  id: string | null;
  name: string | null;
  /** The place of that heading, in an order of the operator's. Once the row has left, no list says it any more. */
  at: number | undefined;
}

/** After a release the rows are still settling: the list is being read again, and what it brings is the opening. */
export const SETTLE_MS = 2_000;
/** How long the rows of a move made here follow it: until its answer and the next list are surely there. */
export const FOLLOW_MS = 10_000;

const spots = new Map<string, Spot>();
/** The terminals of the last list, and whether any row was held back since the rows were last let go of. */
let listed: ReadonlySet<string> = new Set();
let holding = false;
let settleUntil = 0;
const followTerms = new Map<string, number>();
const followGroups = new Map<string, number>();
let version = 0;
const listeners = new Set<() => void>();

function tell(): void {
  listeners.forEach((l) => l());
}

function changed(): void {
  version += 1;
  tell();
}

/** The same rows, each under the heading it was first drawn under. The input itself when none is held back. */
export function holdPlaces(rows: HubRow[]): HubRow[] {
  const now = Date.now();
  const follows = (until: number | undefined): boolean => until !== undefined && now < until;
  let held = false;
  listed = new Set(rows.map((r) => r.term.id));
  const out = rows.map((r) => {
    const { id } = r.term;
    const spot = spots.get(id);
    if (
      spot === undefined ||
      spot.id === r.placeId ||
      now < settleUntil ||
      follows(followTerms.get(id)) ||
      (r.group !== null && follows(followGroups.get(r.group)))
    ) {
      spots.set(id, { id: r.placeId, name: r.placeName, at: r.term.order_block });
      return r;
    }
    held = true;
    return { ...r, placeId: spot.id, placeName: spot.name, ...(spot.at === undefined ? {} : { placeAt: spot.at }) };
  });
  holding ||= held;
  return held ? out : rows;
}

/**
 * Every row goes where it belongs. With none held back each stands there already: the spots are right as they are, and
 * nobody draws the lists again. So opening another terminal is one drawing of its page and not two.
 */
function letGo(): void {
  followTerms.clear();
  followGroups.clear();
  settleUntil = Date.now() + SETTLE_MS;
  if (!holding) {
    for (const id of [...spots.keys()]) if (!listed.has(id)) spots.delete(id);
    return;
  }
  holding = false;
  spots.clear();
  version += 1;
}

/** The list is opened anew: every row goes where it belongs. */
export function releasePlaces(): void {
  letGo();
  tell();
}

/**
 * For what opens a list: the page as it mounts, a terminal's page with each terminal (`key`). The rows are let go
 * of while it renders, so what is painted first is the new order and not the old one for one frame.
 */
export function useFreshPlaces(key: string | null): void {
  const last = useRef<string | null | undefined>(undefined);
  if (last.current !== key) {
    last.current = key;
    letGo();
  }
  useLayoutEffect(tell, [key]);
}

/** The operator moved these terminals, or everything in these groups, in this tab. */
export function followNow({ terms = [], groups = [] }: { terms?: readonly string[]; groups?: readonly string[] }): void {
  const until = Date.now() + FOLLOW_MS;
  for (const id of terms) followTerms.set(id, until);
  for (const id of groups) followGroups.set(id, until);
  changed();
}

function onShown(): void {
  if (document.visibilityState === "visible") releasePlaces();
}

function subscribe(l: () => void): () => void {
  if (listeners.size === 0) document.addEventListener("visibilitychange", onShown);
  listeners.add(l);
  return () => {
    listeners.delete(l);
    if (listeners.size === 0) document.removeEventListener("visibilitychange", onShown);
  };
}

const read = (): number => version;

/** Changes whenever `holdPlaces` may answer differently for the same rows. */
export function useHeldPlaces(): number {
  return useSyncExternalStore(subscribe, read, read);
}

export function resetPlacesForTest(): void {
  spots.clear();
  followTerms.clear();
  followGroups.clear();
  settleUntil = 0;
  holding = false;
  listed = new Set();
  changed();
}
