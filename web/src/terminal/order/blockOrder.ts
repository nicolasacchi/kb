// The operator's own order of the blocks: the projects and the named groups, as whole pieces of a list. The list says
// it on each row (`order_block`, server side: crates/kb-server/src/terminal/order.rs). Pure: no React, no DOM.
//
// While nobody moved a block, no row says a place, and each list puts the blocks in its own way: by name beside an
// open terminal (`hub/columnOrder.ts`), who needs you first on the Terminals page (`hub/hubGroups.ts`). From the
// first move on EVERY block has a place, and every list has the same order. A project may stand between two groups:
// a block goes where it is put. A new one is at the end, and the daemon keeps the place of one without a terminal.

import type { TermOrderBlockMove } from "../../api/generated/TermOrderBlockMove";
import type { TermRow } from "../../api/terms";
import { cwdProject, type HubRow } from "../hub/termHub";
import { blockOf, keepsOrder } from "./ownOrder";

/** The most blocks one request may name (`MAX_ROWS` of the daemon). */
const MAX_BLOCKS = 500;
const LAST = Number.POSITIVE_INFINITY;

/** The block a row is DRAWN in, which may still be the one it was in before (`groups/heldPlaces.ts`). */
export const blockKey = (r: Pick<HubRow, "placeId" | "project">): string => (r.placeId === null ? `project:${r.project}` : `group:${r.placeId}`);

/** The place of each block that has one; empty while nobody moved a block. */
export function blockPlaces(rows: readonly HubRow[]): ReadonlyMap<string, number> {
  const places = new Map<string, number>();
  const kept = new Map<string, number>();
  for (const r of rows) {
    const at = r.term.order_block;
    if (at === undefined) continue;
    const key = blockKey(r);
    // A row that is only still drawn here says the place of the block it went to: what counts is where it was drawn.
    const stays = blockOf(r) === key;
    const to = stays ? places : kept;
    if (!to.has(key)) to.set(key, stays ? at : (r.placeAt ?? at));
  }
  return new Map([...kept, ...places]);
}

/** The operator moved a block, so all of them stand still. */
export const blocksStandStill = (rows: readonly HubRow[]): boolean => rows.some((r) => r.term.order_block !== undefined);

/** Two blocks by their place; 0 when neither has one. */
export function byPlace(places: ReadonlyMap<string, number>, a: string, b: string): number {
  const x = places.get(a) ?? LAST;
  const y = places.get(b) ?? LAST;
  return x === y ? 0 : x < y ? -1 : 1;
}

/** A list without headings: the rows block after block, each block as it was. The input itself while no block has a place. */
export function inBlockOrder(rows: HubRow[], all: readonly HubRow[]): HubRow[] {
  const places = blockPlaces(all);
  return places.size === 0 ? rows : [...rows].sort((a, b) => byPlace(places, blockKey(a), blockKey(b)));
}

/** The blocks that can be moved: the daemon keeps an order and knows the block by this name. */
export function movableBlocks(rows: readonly HubRow[]): ReadonlySet<string> {
  return new Set(rows.filter((r) => keepsOrder(r) && blockOf(r) === blockKey(r)).map(blockKey));
}

/** What to ask for, and the block's place among those that are shown. */
export interface BlockStep {
  ask: TermOrderBlockMove;
  /** Counted from 1. */
  place: number;
  of: number;
}

/**
 * Move `block` to `index` of `shown`. `all`: every block, in the order this same list would have them, so that one that
 * is not shown now (a filter hides it) stays where it was.
 */
function stepTo(shown: readonly string[], all: readonly string[], block: string, index: number): BlockStep | null {
  const from = shown.indexOf(block);
  if (from === -1 || index === from || index < 0 || index >= shown.length) return null;
  const rest = shown.filter((b) => b !== block);
  const to = index === 0 ? { before: rest[0] } : { after: rest[index - 1] };
  const here = new Set(shown);
  const left = [...shown];
  // This list's own order in the places its blocks have among all.
  const named = all.map((b) => (here.has(b) ? (left.shift() ?? b) : b));
  const blocks = [...named, ...left];
  return blocks.length > MAX_BLOCKS ? null : { ask: { block, ...to, blocks }, place: index + 1, of: shown.length };
}

/** One up (-1) or down (1), or null at the end. */
export const stepBlock = (shown: readonly string[], all: readonly string[], block: string, dir: 1 | -1): BlockStep | null =>
  stepTo(shown, all, block, shown.indexOf(block) + dir);

/** Directly before or after the block `over`. Null when that is where it is. */
export function stepBlockTo(shown: readonly string[], all: readonly string[], block: string, over: string, side: "before" | "after"): BlockStep | null {
  const at = shown.filter((b) => b !== block).indexOf(over);
  return at === -1 ? null : stepTo(shown, all, block, at + (side === "after" ? 1 : 0));
}

/** The block of a listed terminal, by the rule of the daemon (`block_of`). */
function blockOfTerm(t: TermRow): string | null {
  if (t.group && t.group_alone !== true) return `group:${t.group}`;
  if (t.project !== undefined) return `project:${t.project}`;
  return t.cwd ? `project:${cwdProject(t.cwd)}` : null;
}

/** What the list will say after `ask`, by the rule of the daemon (`Doc::arrange_blocks`): shown until it has answered. */
export function afterBlockMove(terms: readonly TermRow[], ask: TermOrderBlockMove): TermRow[] {
  const had = new Map<string, number>();
  for (const t of terms) {
    const block = blockOfTerm(t);
    if (block !== null && t.order_block !== undefined) had.set(block, t.order_block);
  }
  const order = [...had].sort((a, b) => a[1] - b[1]).map(([block]) => block);
  ask.blocks.forEach((block, i) => {
    if (order.includes(block)) return;
    const next = ask.blocks.find((b) => order.includes(b));
    if (i > 0) order.splice(order.indexOf(ask.blocks[i - 1]) + 1, 0, block);
    else order.splice(next === undefined ? order.length : order.indexOf(next), 0, block);
  });
  const to = ask.before ?? ask.after;
  if (to !== undefined && to !== ask.block && order.includes(to) && order.includes(ask.block)) {
    order.splice(order.indexOf(ask.block), 1);
    order.splice(order.indexOf(to) + (ask.before === undefined ? 1 : 0), 0, ask.block);
  }
  return terms.map((t) => {
    const at = order.indexOf(blockOfTerm(t) ?? "");
    return at === -1 || at === t.order_block ? t : { ...t, order_block: at };
  });
}
