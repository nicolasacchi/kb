// The rows of the turn list. Pure: blocks in, rows out.
//
// A block is one prompt and everything the agent did until the next one. A short list draws one row
// per block. A long one is windowed, and a block of an agent's long run is then cut into several rows,
// so the rows on the screen are all that is mounted.
//
// The cuts stand at fixed ordinals, never at a count from the start of the block: older turns load in
// front of the first block, and a counted cut would move every row after them (new keys, so new
// elements, and every measured height lost).

import type { Turn } from "../../api/generated/Turn";
import {
  NO_WORK,
  sameTurnWork,
  workLayout,
  type BlockWork,
  type FoldOverride,
  type KindStates,
  type TurnBlock,
  type TurnWork,
} from "./convKinds";
import type { ConvPlace, ReadingPlace } from "./readingPlace";

/** Turns with ordinals in one span of this many share a row. */
export const ROW_TURNS = 10;
/** At least this many turns stay mounted above and below the ones in view. */
export const OVERSCAN_TURNS = 12;
/** What a turn with nothing open in it is about as tall as, and what a character of its text adds. */
const TURN_PX = 44;
const CHAR_PX = 0.25;

export const blockKey = (b: TurnBlock): string => b.human?.id ?? b.assistants[0]?.id ?? "empty";

export const blockTurns = (b: TurnBlock): Turn[] => (b.human ? [b.human, ...b.assistants] : [...b.assistants]);

// ----------------------------------------------------------------- the work runs of each block

/** What decides a block's work runs, besides its turns. */
export interface WorkInputs {
  /** Runs are grouped (the desktop view with the work fold on). */
  on: boolean;
  states: KindStates;
  overrides: ReadonlyMap<string, FoldOverride>;
  openRuns: ReadonlySet<string>;
  activeKey: string | null;
  /** The turn a line of the list stands before: no run crosses it. */
  breakAt?: string | null;
  /** More of those, one per run of messages that was left behind and one per turn after such a run. */
  breaks?: ReadonlySet<string>;
}

/** A block with its work runs laid out. The runs cross turns, so they are laid out per block and never per row. */
export interface BlockLayout {
  block: TurnBlock;
  inputs: WorkInputs;
  work: BlockWork;
}

const ofTurns = (ids: readonly string[], key: string): boolean => ids.some((id) => key.startsWith(`${id}:`));

/** Whether the two override maps agree on every key that belongs to one of these turns. */
export function sameOverridesFor(ids: readonly string[], a: ReadonlyMap<string, FoldOverride>, b: ReadonlyMap<string, FoldOverride>): boolean {
  if (a === b) return true;
  let na = 0;
  for (const [k, v] of a) {
    if (!ofTurns(ids, k)) continue;
    na += 1;
    if (b.get(k) !== v) return false;
  }
  let nb = 0;
  for (const k of b.keys()) if (ofTurns(ids, k)) nb += 1;
  return na === nb;
}

/** The same question for the opened runs (their keys start with a turn id too). */
function sameOpenRunsFor(ids: readonly string[], a: ReadonlySet<string>, b: ReadonlySet<string>): boolean {
  if (a === b) return true;
  let na = 0;
  for (const k of a) {
    if (!ofTurns(ids, k)) continue;
    na += 1;
    if (!b.has(k)) return false;
  }
  let nb = 0;
  for (const k of b) if (ofTurns(ids, k)) nb += 1;
  return na === nb;
}

/** A moved active hit concerns a block only when it leaves or enters one of its turns. */
function sameActiveFor(ids: readonly string[], a: string | null, b: string | null): boolean {
  if (a === b) return true;
  return !(a !== null && ofTurns(ids, a)) && !(b !== null && ofTurns(ids, b));
}

function sameBlock(a: TurnBlock, b: TurnBlock): boolean {
  if (a.human !== b.human || a.assistants.length !== b.assistants.length) return false;
  return a.assistants.every((t, i) => t === b.assistants[i]);
}

function sameLayout(was: BlockLayout, block: TurnBlock, now: WorkInputs): boolean {
  const old = was.inputs;
  if (!sameBlock(was.block, block) || old.on !== now.on || old.states !== now.states) return false;
  const sameBreak = (old.breakAt ?? null) === (now.breakAt ?? null);
  if (sameBreak && old.breaks === now.breaks && old.overrides === now.overrides && old.openRuns === now.openRuns && old.activeKey === now.activeKey) return true;
  const ids = blockTurns(block).map((t) => t.id);
  return (
    (sameBreak || !ids.some((id) => id === old.breakAt || id === now.breakAt)) &&
    (old.breaks === now.breaks || ids.every((id) => (old.breaks?.has(id) ?? false) === (now.breaks?.has(id) ?? false))) &&
    sameOverridesFor(ids, old.overrides, now.overrides) &&
    sameOpenRunsFor(ids, old.openRuns, now.openRuns) &&
    sameActiveFor(ids, old.activeKey, now.activeKey)
  );
}

/** Every block with its runs. A block nothing happened to keeps the layout it has in `prev`. */
export function layoutBlocks(prev: readonly BlockLayout[], blocks: readonly TurnBlock[], inputs: WorkInputs): BlockLayout[] {
  const before = new Map(prev.map((l) => [blockKey(l.block), l]));
  return blocks.map((block) => {
    const was = before.get(blockKey(block));
    if (was && sameLayout(was, block, inputs)) return { block, inputs, work: was.work };
    const work = inputs.on ? workLayout(block.assistants, inputs.states, inputs.overrides, inputs.openRuns, inputs.activeKey, inputs.breakAt, inputs.breaks) : NO_WORK;
    return { block, inputs, work };
  });
}

// ----------------------------------------------------------------- blocks to rows

export interface ListRow {
  /** Names the row for React and for its measured height: the same while turns arrive above or below it. */
  key: string;
  block: TurnBlock;
  /** The turns it draws, in order. A turn folded away whole inside a work run is in no row. */
  turns: Turn[];
  work: BlockWork;
  /** The last row of its block: the line under the exchange is its. */
  end: boolean;
  /** The turns it stands for, folded ones included, counted from 1 over the whole list. */
  from: number;
  to: number;
}

/** One row per block. Only the first block can be without its prompt (it is not loaded yet), so one fixed key is enough for it. */
export function blockRows(layouts: readonly BlockLayout[]): ListRow[] {
  let at = 0;
  return layouts.map(({ block, work }) => {
    const all = blockTurns(block);
    const from = at + 1;
    at += all.length;
    return { key: block.human?.id ?? "head", block, turns: all.filter((t) => !work.get(t.id)?.covered), work, end: true, from, to: at };
  });
}

/**
 * The rows of a windowed list: a block is cut where a turn's ordinal enters a new span of `ROW_TURNS`.
 * The row with the prompt runs on through the span after the prompt's own, so a prompt and its next
 * `ROW_TURNS` ordinals are always one row, wherever the prompt stands: short blocks are never cut.
 */
export function splitRows(layouts: readonly BlockLayout[]): ListRow[] {
  const rows: ListRow[] = [];
  let at = 0;
  for (const { block, work } of layouts) {
    let row: ListRow | null = null;
    /** The last span the open row takes turns from. */
    let until = -1;
    for (const t of blockTurns(block)) {
      at += 1;
      if (work.get(t.id)?.covered) continue;
      const span = Math.floor(t.ordinal / ROW_TURNS);
      if (row !== null && span <= until) {
        row.turns.push(t);
        continue;
      }
      const prompt = t === block.human;
      until = prompt ? span + 1 : span;
      // One span never starts two rows without a prompt, so its number names the row.
      row = { key: prompt ? t.id : `span:${span}`, block, turns: [t], work, end: false, from: at, to: at };
      rows.push(row);
    }
    if (row !== null) row.end = true;
  }
  rows.forEach((r, i) => {
    r.to = i + 1 < rows.length ? rows[i + 1].from - 1 : at;
  });
  return rows;
}

/** Drawn turn id to the index of its row. */
export function indexRows(rows: readonly ListRow[]): ReadonlyMap<string, number> {
  const out = new Map<string, number>();
  rows.forEach((r, i) => {
    for (const t of r.turns) out.set(t.id, i);
  });
  return out;
}

/** What the list draws right now. */
export interface Drawn {
  blocks: readonly TurnBlock[];
  rows: readonly ListRow[];
  rowOf: ReadonlyMap<string, number>;
}

/** The turn that stands for `id` in the list: itself, or the one with the row of the run it is folded into. Null when `id` is not held. */
export function drawnTurn({ blocks, rowOf }: Drawn, id: string): string | null {
  if (rowOf.has(id)) return id;
  for (const b of blocks) {
    let last: string | null = null;
    for (const t of blockTurns(b)) {
      if (rowOf.has(t.id)) last = t.id;
      if (t.id === id) return last;
    }
  }
  return null;
}

/** The index of the row that shows `id`, or shows what stands for it. */
export function rowIndexOf(d: Drawn, id: string): number | undefined {
  const shown = drawnTurn(d, id);
  return shown === null ? undefined : d.rowOf.get(shown);
}

/** The rows to mount for the rows `start..end` in view: enough on each side for `OVERSCAN_TURNS` turns, and the ranges in `keep`. */
export function mountedRows(rows: readonly ListRow[], start: number, end: number, keep: ReadonlyArray<readonly [number, number]> = []): number[] {
  let a = start;
  for (let n = 0; a > 0 && n < OVERSCAN_TURNS; ) {
    a -= 1;
    n += rows[a].turns.length;
  }
  let z = end;
  for (let n = 0; z < rows.length - 1 && n < OVERSCAN_TURNS; ) {
    z += 1;
    n += rows[z].turns.length;
  }
  const want = new Set<number>();
  for (const [from, to] of [[a, z] as const, ...keep]) for (let i = from; i <= to; i += 1) want.add(i);
  return [...want].sort((x, y) => x - y);
}

/** A first guess at a row's height, until it is measured: a long answer is not taken for a short one. */
export function estimateRowPx(row: ListRow): number {
  let px = 0;
  for (const t of row.turns) {
    px += TURN_PX;
    for (const item of t.items) if (item.item === "Prose") px += item.text.length * CHAR_PX;
  }
  return Math.round(px);
}

/** What a screen reader hears of a row: a windowed list holds only the rows near the screen, so each says where it is. */
export function rowLabel(row: ListRow, total: number): string {
  return row.from === row.to ? `Turn ${row.from} of ${total}` : `Turns ${row.from} to ${row.to} of ${total}`;
}

// ----------------------------------------------------------------- a held selection

/** What a text selection touches: its first and last turn in list order, and their blocks at that moment. */
export interface HeldSelection {
  from: string;
  to: string;
  blocks: readonly TurnBlock[];
}

/**
 * The blocks to draw while a selection is held: each held block keeps the turns it had. A held block
 * without its prompt can only be the list's first; what loaded in front of it since still joins it.
 */
export function withHeld(blocks: readonly TurnBlock[], held: readonly TurnBlock[]): TurnBlock[] {
  return blocks.map((b) => {
    for (const h of held) {
      if (h.human !== null) {
        if (b.human?.id === h.human.id) return h;
        continue;
      }
      const at = b.assistants.findIndex((t) => t.id === h.assistants[0]?.id);
      if (at === 0 && b.human === null) return h;
      if (at >= 0) return { human: b.human, assistants: [...b.assistants.slice(0, at), ...h.assistants] };
    }
    return b;
  });
}

// ----------------------------------------------------------------- places

/** A turn that stood in view before older turns loaded, `top` px under the list's edge. */
export interface EdgeTurn {
  key: string;
  top: number;
  work: TurnWork | undefined;
  /** For the turn at the edge itself: what was being read in it. */
  place?: ReadingPlace;
}

/**
 * What to hold still when older turns load above: the first turn in view that still renders what it did.
 * The turn at the edge may not: a work run cut off by the old start of the list now begins higher up
 * and takes its steps along.
 */
export function keptPlace(edge: readonly EdgeTurn[], d: Drawn): ReadingPlace | null {
  let changed: ReadingPlace | null = null;
  for (const t of edge) {
    const i = d.rowOf.get(t.key);
    if (i === undefined) continue;
    const at: ReadingPlace = { key: t.key, path: [], above: 0, gap: t.top };
    if (sameTurnWork(t.work, d.rows[i].work.get(t.key))) return t.place ?? at;
    changed ??= at;
  }
  if (changed !== null || edge.length === 0) return changed;
  const key = drawnTurn(d, edge[0].key);
  return key === null ? null : { key, path: [], above: 0, gap: edge[0].top };
}

/** A remembered place in the list as it is now; null when its exchange is not loaded. */
export function openingPlace(place: ConvPlace, d: Drawn): ReadingPlace | null {
  const { above, gap } = place;
  if (place.at !== undefined) {
    const key = drawnTurn(d, place.at);
    if (key === place.at) return { key, path: place.path, above, gap };
    if (key !== null) return { key, path: [], above: 0, gap: 0 };
  }
  const block = d.blocks.find((b) => blockTurns(b).some((t) => t.id === place.turnId));
  if (!block) return null;
  const ids = blockTurns(block)
    .map((t) => t.id)
    .filter((id) => d.rowOf.has(id));
  const start: ReadingPlace = { key: ids[0], path: [], above: 0, gap: 0 };
  if (place.at !== undefined) return start;
  // By the exchange alone: the first index of the path counts the turns drawn in it.
  const [nth, ...path] = place.path;
  if (nth === undefined) return above > 0 ? { ...start, key: ids[ids.length - 1], above: 1 } : { ...start, gap };
  return nth < ids.length ? { key: ids[nth], path, above, gap } : start;
}
