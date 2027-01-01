// WINDOWS: what a window can be about, for the button that chooses it: everything, the named groups, and the projects
// that have a running terminal. Each says how many of its terminals wait. Pure.

import type { NamedGroup } from "../../api/generated/NamedGroup";
import { byGroupName } from "../groups/groupPlace";
import type { TermMarks } from "../notify/attention";
import { needWord } from "../needs/needsYou";
import { scopeRows } from "./scope";
import { scopeFrom, scopeKey, type Scope } from "./scopeHere";
import { hubFilterOptions, UNPLACED_PROJECT, type HubRow } from "./termHub";

export const EVERYTHING = "Everything";

export interface ScopeOption {
  key: string;
  scope: Scope | null;
  name: string;
  /** "2 need you · 1 finished", or "" when nobody waits. */
  waits: string;
}

export interface ScopeOptions {
  everything: ScopeOption;
  groups: ScopeOption[];
  projects: ScopeOption[];
}

/** "2 need you · 1 finished": a snoozed question is not counted, and no terminal twice. */
function waitsOf(rows: readonly HubRow[], marks: TermMarks, snoozed: ReadonlyMap<string, unknown> | undefined): string {
  const needs = rows.filter((r) => r.tier === "needs" && snoozed?.has(r.term.session_id ?? "") !== true).length;
  const finished = rows.filter((r) => r.tier !== "needs" && marks[r.term.id]?.finishedUnseen === true).length;
  return [needs > 0 ? `${needs} ${needWord(needs)}` : "", finished > 0 ? `${finished} finished` : ""].filter((s) => s !== "").join(" \u00b7 ");
}

/**
 * `rows`: every terminal. `groups`: the open ones the page has read. Of those an agent made, only one that has a
 * heading in the lists is offered.
 */
export function scopeOptions(
  rows: HubRow[],
  groups: readonly NamedGroup[],
  marks: TermMarks,
  snoozed: ReadonlyMap<string, unknown> | undefined,
): ScopeOptions {
  const live = rows.filter((r) => r.run !== "ended");
  const option = (scope: Scope | null, name: string): ScopeOption => ({
    key: scopeKey(scope),
    scope,
    name,
    waits: waitsOf(scopeRows(rows, scope), marks, snoozed),
  });
  const named = new Map(groups.filter((g) => g.kept).map((g) => [g.id, g.name]));
  for (const r of live) if (r.group !== null && r.groupName !== null && !r.groupAlone) named.set(r.group, r.groupName);
  return {
    everything: option(null, EVERYTHING),
    groups: [...named]
      .map(([id, name]) => ({ id, name }))
      .sort(byGroupName)
      .flatMap(({ id, name }) => (scopeFrom(null, id) === null ? [] : [option({ group: id }, name)])),
    projects: hubFilterOptions(live).projects.flatMap((p) =>
      p === UNPLACED_PROJECT || scopeFrom(p, null) === null ? [] : [option({ project: p }, p)],
    ),
  };
}

/** What a terminal belongs to: its group, else its project. Null while nobody can say. */
export function placeOf(row: HubRow): { scope: Scope; name: string } | null {
  if (row.group !== null && row.groupName !== null) {
    const scope = scopeFrom(null, row.group);
    if (scope !== null) return { scope, name: row.groupName };
  }
  const scope = row.project === UNPLACED_PROJECT ? null : scopeFrom(row.project, null);
  return scope === null ? null : { scope, name: row.project };
}
