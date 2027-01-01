// TERMSWITCH — the header switcher's model, as pure functions. Rows come from
// HUBCORE (`joinHub` + `orderHub`, nothing re-derived here); the attention
// marks come from TERMNOTIFY's store, passed in as a plain argument.
//
// In a window of one project or group (`hub/scope.ts`) `groups`, `flat`, `open` and the counts are its own terminals,
// `elsewhere` is the others, and the phone's sheet has all of them.

import type { TermRow } from "../../api/terms";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { hereLabel } from "../groups/groupPlace";
import { columnBlocks, columnOrder } from "../hub/columnOrder";
import { outsideRows } from "../hub/scope";
import { joinHub, orderHub, termHarness, type HubPrefs, type HubRow } from "../hub/termHub";
import { groupSheet, heldRows } from "../hub/switchModel";
import type { RunState } from "../hub/runState";
import type { TermMarks } from "../notify/attention";

export interface SwitcherRow {
  id: string;
  title: string;
  project: string;
  harness: string;
  tier: HubRow["tier"];
  /** What the terminal is doing (the hub row's run state; a pin is not one). */
  run: RunState;
  /** One plain-text line saying it: the pending request, the tool in flight, the last line of the turn. */
  headline: string;
  /** Needs the operator: the attention store says so OR the hub tier is `needs`. */
  asks: boolean;
  /** A turn ended unseen; never together with `asks`, never on the current terminal. */
  finished: boolean;
  current: boolean;
  hub: HubRow;
}

export interface SwitcherGroup {
  key: string;
  label: string;
  rows: SwitcherRow[];
}

export interface SwitcherModel {
  /** The blocks of the column, in its order: what the desktop list shows and numbers. */
  groups: SwitcherGroup[];
  /** The same rows as one list: what next and previous walk, on a phone too. */
  flat: SwitcherRow[];
  /** Those of `flat` that this tab keeps alive, for Alt+Shift+Down / Up. */
  open: SwitcherRow[];
  /** The live terminals that are not of this window, in the order of the column; none in a window of everything. */
  elsewhere: SwitcherRow[];
  /** What the phone's sheet shows. */
  sheet: {
    /** This project (or group) and everywhere, needs-you first. */
    groups: SwitcherGroup[];
    /** The terminals this tab keeps alive, in opening order, ended ones included: its Open group. */
    held: SwitcherRow[];
    /** `count` and `needs` of every terminal, as the sheet has them all: the phone has no other place that says who waits elsewhere. */
    count: number;
    needs: number;
  };
  /** Live (not ended) terminals, the current one included. */
  count: number;
  /** Tier-`needs` live terminals: the same count as the hub door badge. */
  needs: number;
}

export function buildSwitcher(
  terms: readonly TermRow[],
  live: readonly LiveStatusRow[],
  prefs: HubPrefs,
  marks: TermMarks,
  currentId: string | null,
  held: readonly string[] = [],
  /** Which heading each row is drawn under for now (`holdPlaces`); the rows' own without it. */
  places: (rows: HubRow[]) => HubRow[] = (rows) => rows,
  /** The rows of this window (`scopeRows`); every one without it. */
  scoped: (rows: HubRow[]) => HubRow[] = (rows) => rows,
): SwitcherModel {
  const ordered = places(orderHub(joinHub(terms, live, prefs)).rows);
  const inside = scoped(ordered);
  const here = ordered.find((r) => r.term.id === currentId);
  const group = here?.placeId ?? null;
  const toRow = (hub: HubRow): SwitcherRow => {
    const current = hub.term.id === currentId;
    const m = Object.prototype.hasOwnProperty.call(marks, hub.term.id) ? marks[hub.term.id] : undefined;
    const asks = m?.asks === true || hub.tier === "needs";
    return {
      id: hub.term.id,
      title: hub.title,
      project: hub.project,
      harness: termHarness(hub.term),
      tier: hub.tier,
      run: hub.run,
      headline: hub.activity.headline,
      asks,
      // The terminal being viewed has no unseen turn end by definition.
      finished: !asks && !current && m?.finishedUnseen === true,
      current,
      hub,
    };
  };
  const groups = columnBlocks(inside).map((b): SwitcherGroup => ({ key: b.key, label: b.name, rows: b.rows.map(toRow) }));
  const flat = groups.flatMap((g) => g.rows);
  const near = groupSheet(ordered, here?.project ?? null, group);
  const listed = [...near.thisProject, ...near.everywhere];
  const own = group === null ? "project" : "group";
  return {
    groups,
    flat,
    open: flat.filter((r) => held.includes(r.id)),
    elsewhere: columnOrder(outsideRows(ordered, inside)).map(toRow),
    sheet: {
      groups: [
        { key: own, label: hereLabel(group), rows: near.thisProject.map(toRow) },
        { key: "everywhere", label: "Everywhere", rows: near.everywhere.map(toRow) },
      ].filter((g) => g.rows.length > 0),
      held: heldRows(ordered, held).map(toRow),
      count: listed.length,
      needs: listed.filter((r) => r.tier === "needs").length,
    },
    count: flat.length,
    needs: flat.filter((r) => r.tier === "needs").length,
  };
}
