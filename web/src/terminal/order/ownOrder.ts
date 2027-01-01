// The operator's own order of the terminals, as the list says it (`order_*`, server side:
// crates/kb-server/src/terminal/order.rs). Pure: no React, no DOM.
//
// Once a row was moved, its block (a project, or a named group) stands still: its rows are in the order of
// `order_at`, whatever their terminals do, and one without a place yet is the newest, at the end. `order_id`
// is the chain of terminals that go on from one another, so a terminal that is started again keeps its place;
// where nobody moved a row, the start of the first of them counts.
//
// Beside an open terminal a block that was never touched stands still too (`hub/columnOrder.ts`).
//
// An older daemon says none of it: then nothing here offers a move.

import type { TermOrderMove } from "../../api/generated/TermOrderMove";
import type { TermRow } from "../../api/terms";
import type { HubRow } from "../hub/termHub";

/** The most rows one request may name (`MAX_ROWS` of the daemon). */
const MAX_ROWS = 500;

const cmp = (a: number | string, b: number | string): number => (a < b ? -1 : a > b ? 1 : 0);
const LAST = Number.POSITIVE_INFINITY;

/** Its block stands still. */
export const isFixed = (r: Pick<HubRow, "term">): boolean => r.term.order_fixed === true;

/** The daemon keeps an order, and can say it now. */
export const keepsOrder = (r: Pick<HubRow, "term">): boolean => r.term.order_fixed !== undefined;

/** When the first terminal of its chain started (unix seconds; 0: not known). */
export const sinceOf = (r: Pick<HubRow, "term">): number => r.term.order_since_unix ?? r.term.started_unix ?? 0;

/** The older chain first, then by id: what is left when nothing else tells two rows apart. */
export const byChain = (a: Pick<HubRow, "term">, b: Pick<HubRow, "term">): number =>
  cmp(a.term.order_id ?? LAST, b.term.order_id ?? LAST) || cmp(a.term.id, b.term.id);

/** Two rows of blocks that stand still. */
export const byOwnOrder = (a: Pick<HubRow, "term">, b: Pick<HubRow, "term">): number =>
  cmp(a.term.order_at ?? LAST, b.term.order_at ?? LAST) || cmp(sinceOf(a), sinceOf(b)) || byChain(a, b);

/** The rows that stand still first, in their order; 0 when neither does. */
export function fixedFirst(a: Pick<HubRow, "term">, b: Pick<HubRow, "term">): number {
  if (isFixed(a) !== isFixed(b)) return isFixed(a) ? -1 : 1;
  return isFixed(a) ? byOwnOrder(a, b) : 0;
}

/** The block a row stands in, by the rule of the daemon (`block_of`); null while its folder is not known. */
export function blockOf(r: Pick<HubRow, "term" | "group" | "groupAlone" | "project">): string | null {
  if (r.group !== null && !r.groupAlone) return `group:${r.group}`;
  return r.term.project === undefined && r.term.cwd === "" ? null : `project:${r.project}`;
}

/** Where a move puts a row: what to ask for, and its place among the rows that are shown. */
export interface OrderStep {
  ask: TermOrderMove;
  /** Counted from 1. */
  place: number;
  of: number;
}

/** The rows of a list that have a place, or can get one, as `id` sees them. */
function placeable(list: readonly HubRow[], id: string): HubRow[] {
  const me = list.find((r) => r.term.id === id);
  if (me === undefined || me.run === "ended") return [];
  return list.filter((r) => {
    if (r === me) return keepsOrder(r) && blockOf(r) !== null;
    // An ended one is in a list only while this tab holds it. The one this terminal goes on from is no neighbour.
    const twin = r.term.order_id !== undefined && r.term.order_id === me.term.order_id;
    return blockOf(r) !== null && !twin && (r.run !== "ended" || r.term.order_id !== undefined);
  });
}

/**
 * Move `id` to `index` of the rows of its list. `all` is every row of the page, in the order it is shown elsewhere:
 * the other rows of the same blocks are named too, so that they stay where they were.
 */
function stepTo(rows: readonly HubRow[], all: readonly HubRow[], id: string, index: number): OrderStep | null {
  const from = rows.findIndex((r) => r.term.id === id);
  if (from === -1 || index === from || index < 0 || index >= rows.length) return null;
  const rest = rows.filter((r) => r.term.id !== id);
  const to = index === 0 ? { before: rest[0].term.id } : { after: rest[index - 1].term.id };
  const shown = new Set(rows.map((r) => r.term.id));
  const blocks = new Set(rows.map(blockOf));
  const left = [...rows];
  const named = all
    .filter((r) => shown.has(r.term.id) || (r.run !== "ended" && blocks.has(blockOf(r))))
    // This list's own order in the places its rows have among all.
    .map((r) => (shown.has(r.term.id) ? (left.shift() ?? r) : r));
  const asked = [...named, ...left].flatMap((r) => {
    const block = blockOf(r);
    return block === null ? [] : [{ term: r.term.id, block }];
  });
  if (asked.length > MAX_ROWS) return null;
  return { ask: { term: id, ...to, rows: asked }, place: index + 1, of: rows.length };
}

/** One up (-1) or down (1) in its list, or null at the end of it. */
export function stepBy(list: readonly HubRow[], all: readonly HubRow[], id: string, dir: 1 | -1): OrderStep | null {
  const rows = placeable(list, id);
  return stepTo(rows, all, id, rows.findIndex((r) => r.term.id === id) + dir);
}

export function stepToTop(list: readonly HubRow[], all: readonly HubRow[], id: string): OrderStep | null {
  return stepTo(placeable(list, id), all, id, 0);
}

/** Directly before or after the row `over` of the same list. Null when that is where it is. */
export function stepNextTo(
  list: readonly HubRow[],
  all: readonly HubRow[],
  id: string,
  over: string,
  side: "before" | "after",
): OrderStep | null {
  const rows = placeable(list, id);
  const at = rows.filter((r) => r.term.id !== id).findIndex((r) => r.term.id === over);
  return at === -1 ? null : stepTo(rows, all, id, at + (side === "after" ? 1 : 0));
}

const chainOf = (t: TermRow): string => (t.order_id === undefined ? `t:${t.id}` : `c:${t.order_id}`);

/** What the list will say after `ask`, by the rule of the daemon (`Doc::arrange`): shown until it has answered. */
export function afterMove(terms: readonly TermRow[], ask: TermOrderMove): TermRow[] {
  const byId = new Map(terms.map((t) => [t.id, t]));
  const asked = ask.rows.flatMap((r) => byId.get(r.term) ?? []);
  const had = terms.filter((t) => t.order_at !== undefined).sort((a, b) => cmp(a.order_at ?? LAST, b.order_at ?? LAST));
  const order = [...new Set(had.map(chainOf))];
  asked.forEach((t, i) => {
    const chain = chainOf(t);
    if (order.includes(chain)) return;
    const next = asked.slice(i + 1).find((o) => order.includes(chainOf(o)));
    if (i > 0) order.splice(order.indexOf(chainOf(asked[i - 1])) + 1, 0, chain);
    else order.splice(next === undefined ? order.length : order.indexOf(chainOf(next)), 0, chain);
  });
  const mine = byId.get(ask.term);
  const to = byId.get(ask.before ?? ask.after ?? "");
  if (mine !== undefined && to !== undefined && chainOf(mine) !== chainOf(to)) {
    order.splice(order.indexOf(chainOf(mine)), 1);
    order.splice(order.indexOf(chainOf(to)) + (ask.before === undefined ? 1 : 0), 0, chainOf(mine));
  }
  const now = new Set(asked);
  return terms.map((t) =>
    now.has(t) || t.order_at !== undefined ? { ...t, order_fixed: true, order_at: order.indexOf(chainOf(t)) } : t,
  );
}
