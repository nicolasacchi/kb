// WINDOWS: the address of a window that is about one project or group names no terminal when it comes from a bookmark.
// The Terminals page then opens the one that was open there last (`switcher/visits.ts`), when it still runs, in three
// cases only: this tab shows that choice for the first time, or the way here says so (`OPEN_LAST`: the Terminals door
// from another page, and the way back from a terminal that ended). Everywhere else the page is the list: "All
// terminals", Close, Back and a reload. Never on a phone, never in a window of everything, and never when the address
// asks for something else (the launcher, a filter).

import { useEffect, useRef } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { lastOf, noteLast, noteSeen, seen } from "../switcher/visits";
import { asksLast } from "./openLast";
import { scopeRows } from "./scope";
import { scopeKey, useScope } from "./scopeHere";
import { buildHubUrl, type HubRow } from "./termHub";
import { useSwitchRows } from "./useSwitchRows";

/** Of the terminals of the window, the one to open: the last one here, when it runs. */
export function lastInside(key: string, inside: readonly HubRow[]): string | null {
  const id = lastOf(key);
  return id !== null && inside.some((r) => r.term.id === id && r.run !== "ended") ? id : null;
}

/**
 * For the Terminals page. True while a terminal is about to open in its place, so that the list is not drawn first.
 * `plain`: the layout and the address allow it. `ready`: the terminals were read.
 */
export function useOpenLast(inside: readonly HubRow[], { plain, ready, failed }: { plain: boolean; ready: boolean; failed: boolean }): boolean {
  const scope = useScope();
  const key = scopeKey(scope);
  const loc = useLocation();
  const navigate = useNavigate();
  const state: unknown = loc.state;
  // Decided once for each entry, before this visit counts as one.
  const entry = useRef<{ at: string; open: boolean } | null>(null);
  // A choice made on the page itself filters its list: that is no first time, and the page stays a list.
  if (entry.current?.at !== loc.key) entry.current = { at: loc.key, open: scope !== null && plain && (asksLast(state) || (entry.current === null && !seen(key))) };
  if (failed) entry.current.open = false;
  const open = entry.current.open;
  const to = open && ready ? lastInside(key, inside) : null;
  useEffect(() => {
    if (key !== "") noteSeen(key);
  }, [key]);
  useEffect(() => {
    if (open && !ready) return;
    if (to !== null) {
      void navigate(buildHubUrl({ scope, id: to }), { replace: true });
      return;
    }
    if (entry.current !== null) entry.current.open = false;
    if (asksLast(state)) void navigate(loc.pathname + loc.search + loc.hash, { replace: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once for each entry, when the terminals are there
  }, [loc.key, open && !ready, to]);
  return open && (!ready || to !== null);
}

/** For a terminal's page: `active` is the last one of this window, when it belongs to it. */
export function useNoteLast(active: string | null): void {
  const scope = useScope();
  const key = scopeKey(scope);
  const rows = useSwitchRows();
  const inside = active !== null && scope !== null && scopeRows(rows, scope).some((r) => r.term.id === active);
  useEffect(() => {
    // The way from here to the list is not the first time that this tab shows the choice.
    if (key !== "") noteSeen(key);
    if (inside && active !== null) noteLast(key, active);
  }, [key, inside, active]);
}
