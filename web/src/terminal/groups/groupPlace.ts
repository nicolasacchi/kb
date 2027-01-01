// Where a row stands in the lists of terminals: under its project, or under a group with a name of its own
// (`/api/groups`). Pure. A row says two things that can differ for a while: the group it IS in (`group` and the
// facts beside it) and the heading it is DRAWN under (`placeId`), which `heldPlaces.ts` keeps still while it is
// looked at. The page, the column, the small rail, the header and the keys all read the second one, here.

import type { TermRow } from "../../api/terms";
import type { GroupBy } from "../../api/generated/GroupBy";
import type { NamedGroup } from "../../api/generated/NamedGroup";
import type { HubRow } from "../hub/termHub";
import { byChain, fixedFirst, sinceOf } from "../order/ownOrder";

/** Plain values only: a row is compared field by field (`HubItem`). */
export interface RowGroup {
  /** The id of the open named group it is in. */
  group: string | null;
  groupName: string | null;
  /** Who put it there, with what tool, and when (unix seconds). */
  groupBy: GroupBy | null;
  groupHarness: string | null;
  groupAt: number | null;
  /** An agent made that group, nobody kept it and nothing else stands in it: it has no heading. */
  groupAlone: boolean;
  /** The named group whose heading it is drawn under; null is its project. */
  placeId: string | null;
  placeName: string | null;
  /** While it is kept under a heading it has left: the place that one had among the others (`order_block`). */
  placeAt?: number;
}

export const NO_GROUP: RowGroup = {
  group: null,
  groupName: null,
  groupBy: null,
  groupHarness: null,
  groupAt: null,
  groupAlone: false,
  placeId: null,
  placeName: null,
};

/** What the list says of a terminal's group. The daemon names an open group only, so no name is no group. */
export function rowGroup(term: TermRow): RowGroup {
  const { group, group_name: name } = term;
  if (!group || !name) return NO_GROUP;
  const alone = term.group_alone === true;
  return {
    group,
    groupName: name,
    groupBy: term.group_by ?? null,
    groupHarness: term.group_harness ?? null,
    groupAt: term.group_at_unix ?? null,
    groupAlone: alone,
    placeId: alone ? null : group,
    placeName: alone ? null : name,
  };
}

/** Whether `row` stands with the terminal whose project and group these are. */
export function standsWith(row: HubRow, project: string | null, group: string | null): boolean {
  return group !== null ? row.placeId === group : row.placeId === null && project !== null && row.project === project;
}

/** The heading over the terminals that stand with the open one. */
export const hereLabel = (group: string | null): string => (group === null ? "This project" : "This group");

const cmp = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

/** By name, without case and accents; the id where two read the same. */
export function byGroupName(a: { id: string; name: string }, b: { id: string; name: string }): number {
  return a.name.localeCompare(b.name, undefined, { sensitivity: "base" }) || cmp(a.id, b.id);
}

/**
 * The running rows under a group: in the operator's own order when it has one, else the pinned ones and then the
 * oldest first, so a change of state moves none.
 */
export function orderInGroup(rows: readonly HubRow[]): HubRow[] {
  return [...rows].sort(
    (a, b) => fixedFirst(a, b) || Number(b.pinned) - Number(a.pinned) || sinceOf(a) - sinceOf(b) || byChain(a, b),
  );
}

/** The groups to choose from: the operator's own first, then those an agent made and nobody kept. */
export function groupsToChoose(groups: readonly NamedGroup[]): NamedGroup[] {
  const own = (g: NamedGroup): number => (g.kept || g.made_by === undefined ? 0 : 1);
  return groups.filter((g) => g.closed_unix === undefined).sort((a, b) => own(a) - own(b) || byGroupName(a, b));
}

/** The group a session stands in, as the terminals listed now say it. */
export function groupOfSession(terms: readonly TermRow[], sid: string): { id: string; name: string } | null {
  const its = (t: TermRow): boolean => t.session_id === sid || t.ended?.resume.resume_sid === sid;
  const t = terms.find((x) => its(x) && !!x.group && !!x.group_name);
  return t?.group && t.group_name ? { id: t.group, name: t.group_name } : null;
}

// Letters of any script with their marks, digits, a space and simple signs: the rule of the daemon
// (`check_name` in terminal/groups.rs), which has the last word.
const NAME_RE = /^[\p{L}\p{N}\p{M} \-&.,/'+()]+$/u;
export const MAX_GROUP_NAME = 40;

/** What is wrong with a name, or null. */
export function groupNameIssue(name: string): string | null {
  const text = name.trim().replace(/ +/g, " ");
  if (Array.from(text).length > MAX_GROUP_NAME) return `Use at most ${MAX_GROUP_NAME} characters.`;
  return NAME_RE.test(text) && !text.startsWith("-") && /[\p{L}\p{N}]/u.test(text)
    ? null
    : "Use letters, numbers, spaces and simple signs.";
}
