// TERMSWITCH — the header switcher's model, as pure functions. Rows come from
// HUBCORE (`joinHub` + `orderHub`, nothing re-derived here); the attention
// marks come from TERMNOTIFY's store, passed in as a plain argument.

import type { TermRow } from "../../api/terms";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { joinHub, orderHub, termHarness, type HubPrefs, type HubRow } from "../hub/termHub";
import { groupSwitcher, heldRows } from "../hub/switchModel";
import type { RunState } from "../hub/runState";
import type { TermMarks } from "../notify/attention";

/** `asks`: the terminal needs the operator. `finished`: a turn ended unseen. */
export type SwitcherGroupKey = "project" | "everywhere";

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
  key: SwitcherGroupKey;
  label: string;
  rows: SwitcherRow[];
}

export interface SwitcherModel {
  groups: SwitcherGroup[];
  /** Group order, then row order: the order next/prev and the listbox walk. */
  flat: SwitcherRow[];
  /**
   * The terminals this tab keeps alive, in opening order, ended ones included: what the phone sheet's Open
   * group shows and Alt+Shift+Down / Up walk. The groups above do not depend on it.
   */
  held: SwitcherRow[];
  /** Live (not ended) terminals, the current one included. */
  count: number;
  /** Tier-`needs` live terminals: the same count as the hub door badge. */
  needs: number;
}

export const GROUP_LABEL: Readonly<Record<SwitcherGroupKey, string>> = {
  project: "This project",
  everywhere: "Everywhere",
};

export function buildSwitcher(
  terms: readonly TermRow[],
  live: readonly LiveStatusRow[],
  prefs: HubPrefs,
  marks: TermMarks,
  currentId: string | null,
  held: readonly string[] = [],
): SwitcherModel {
  const joined = joinHub(terms, live, prefs);
  const ordered = orderHub(joined);
  const project = joined.find((r) => r.term.id === currentId)?.project ?? null;
  // ONE ordering rule: the hub's `groupSwitcher` (this project, then everywhere; ended dropped;
  // needs-you leads each group). `flat` is exactly `flattenSwitcher`'s walk.
  const g = groupSwitcher(ordered.rows, project);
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
  const mine = g.thisProject.map(toRow);
  const rest = g.everywhere.map(toRow);
  const rows = [...mine, ...rest];
  const groups: SwitcherGroup[] = [];
  if (mine.length > 0) groups.push({ key: "project", label: GROUP_LABEL.project, rows: mine });
  if (rest.length > 0) groups.push({ key: "everywhere", label: GROUP_LABEL.everywhere, rows: rest });
  return {
    groups,
    flat: groups.flatMap((grp) => grp.rows),
    held: heldRows(ordered.rows, held).map(toRow),
    count: rows.length,
    needs: rows.filter((r) => r.tier === "needs").length,
  };
}
