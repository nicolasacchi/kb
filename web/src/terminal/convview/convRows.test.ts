// The rows of the turn list: where a long block is cut, what keeps its key, which turns stay mounted,
// and how a remembered place finds its turn again.

import { describe, expect, it } from "vitest";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { DEFAULT_KIND_STATES, groupTurns, type FoldOverride } from "./convKinds";
import {
  blockRows,
  drawnTurn,
  estimateRowPx,
  indexRows,
  keptPlace,
  layoutBlocks,
  mountedRows,
  openingPlace,
  OVERSCAN_TURNS,
  ROW_TURNS,
  rowIndexOf,
  rowLabel,
  splitRows,
  withHeld,
  type BlockLayout,
  type Drawn,
  type ListRow,
  type WorkInputs,
} from "./convRows";
import { mkTurn } from "./convTurnsFixture.testutil";
import type { ConvPlace } from "./readingPlace";

const prose = (text: string): Item => ({ item: "Prose", text });
const tool = (headline: string): Item =>
  ({
    item: "ToolCall",
    name: "Read",
    kind: "other",
    headline,
    input_view: { kind: "Small", pretty: "" },
    result: { preview: "ok", is_error: false, raw: "" },
    unpaired: false,
    path_for_link: null,
  }) as Item;
const id = (n: number): string => mkTurn(n).id;
const asst = (n: number, items: Item[] = [prose(`answer ${n}`)]): Turn => mkTurn(n, { role: "assistant", items });
/** The turns `from..to` (exclusive); the ordinals in `prompts` are the operator's. */
const turns = (from: number, to: number, prompts: readonly number[] = []): Turn[] =>
  Array.from({ length: to - from }, (_, i) => (prompts.includes(from + i) ? mkTurn(from + i) : asst(from + i)));

const WORK: WorkInputs = { on: true, states: DEFAULT_KIND_STATES, overrides: new Map(), openRuns: new Set(), activeKey: null };
const lay = (ts: readonly Turn[], inputs: WorkInputs = WORK): BlockLayout[] => layoutBlocks([], groupTurns(ts).blocks, inputs);
function draw(ts: readonly Turn[], inputs: WorkInputs = WORK): Drawn {
  const layouts = lay(ts, inputs);
  const rows = splitRows(layouts);
  return { blocks: layouts.map((l) => l.block), rows, rowOf: indexRows(rows) };
}
const idsOf = (r: ListRow): string[] => r.turns.map((t) => t.id);

describe("the rows of a windowed list", () => {
  it("cuts a long run into bounded rows that hold every turn once, in order, and one line under it", () => {
    const ts = turns(0, 600, [0]);
    const rows = splitRows(lay(ts));
    expect(rows.flatMap(idsOf)).toEqual(ts.map((t) => t.id));
    expect(Math.max(...rows.map((r) => r.turns.length))).toBeLessThanOrEqual(2 * ROW_TURNS);
    expect(rows.length).toBeGreaterThan(20);
    expect(new Set(rows.map((r) => r.key)).size).toBe(rows.length);
    expect(rows.filter((r) => r.end)).toEqual([rows[rows.length - 1]]);
    // The rows' positions follow one another without a hole.
    expect(rows[0].from).toBe(1);
    rows.slice(1).forEach((r, i) => expect(r.from).toBe(rows[i].to + 1));
    expect(rows[rows.length - 1].to).toBe(600);
  });

  it("never cuts a short block, wherever its prompt stands", () => {
    for (let at = 0; at < ROW_TURNS; at += 1) {
      const rows = splitRows(lay(turns(at, at + ROW_TURNS + 1, [at])));
      expect(rows, `prompt at ${at}`).toHaveLength(1);
      expect(rows[0].end).toBe(true);
    }
  });

  it("keeps the row of every turn when older turns of the same run load above, or newer ones arrive", () => {
    const rowKeys = (ts: Turn[]): Map<string, string> => new Map(splitRows(lay(ts)).flatMap((r) => idsOf(r).map((t) => [t, r.key] as const)));
    const held = rowKeys(turns(203, 400));
    for (const later of [rowKeys(turns(163, 400)), rowKeys(turns(203, 431))]) for (const [turn, key] of held) expect(later.get(turn)).toBe(key);
    // The prompt itself takes in the turns right after it, and nothing further down.
    const whole = rowKeys(turns(195, 400, [195]));
    for (let n = 210; n < 400; n += 1) expect(whole.get(id(n))).toBe(held.get(id(n)));
  });

  it("a turn folded away whole is in no row, is counted, and is stood for by the turn with its run's row", () => {
    const d = draw([mkTurn(0), asst(1, [tool("a")]), ...Array.from({ length: 30 }, (_, i) => asst(2 + i, [tool(`t${i}`)])), asst(32)]);
    expect(d.rows.flatMap(idsOf)).toEqual([id(0), id(1), id(32)]);
    expect(d.rows.map((r) => [r.from, r.to])).toEqual([
      [1, 32],
      [33, 33],
    ]);
    expect(drawnTurn(d, id(20))).toBe(id(1));
    expect(rowIndexOf(d, id(20))).toBe(0);
    expect(drawnTurn(d, id(32))).toBe(id(32));
    expect(drawnTurn(d, "gone")).toBeNull();
  });

  it("a plain list has one row per block, and its first block keeps its key while its prompt is not loaded", () => {
    const rows = blockRows(lay(turns(0, 100, [0, 50])));
    expect(rows.map((r) => [r.key, r.turns.length, r.end])).toEqual([
      [id(0), 50, true],
      [id(50), 50, true],
    ]);
    expect(blockRows(lay(turns(20, 30)))[0].key).toBe(blockRows(lay(turns(10, 30)))[0].key);
  });

  it("guesses a long answer taller than a short one, and says which turns a row holds", () => {
    const [short] = splitRows(lay([mkTurn(0), asst(1)]));
    const [long] = splitRows(lay([mkTurn(0), asst(1, [prose("word ".repeat(400))])]));
    expect(estimateRowPx(long)).toBeGreaterThan(estimateRowPx(short) + 300);
    expect(rowLabel(short, 40)).toBe("Turns 1 to 2 of 40");
    expect(rowLabel({ ...short, to: 1 }, 40)).toBe("Turn 1 of 40");
  });
});

describe("the work runs of the blocks", () => {
  const ts = [mkTurn(0), asst(1, [tool("a"), tool("b")]), mkTurn(2), asst(3, [tool("c"), tool("d")])];

  it("are laid out again only for the block something happened to", () => {
    const { blocks } = groupTurns(ts);
    const before = layoutBlocks([], blocks, WORK);
    const key = `${id(3)}:0:tools`;
    const overrides = new Map<string, FoldOverride>([[key, "open"]]);
    const after = layoutBlocks(before, groupTurns(ts).blocks, { ...WORK, overrides });
    expect(after[0].work).toBe(before[0].work);
    expect(after[1].work).not.toBe(before[1].work);
    const opened = layoutBlocks(after, blocks, { ...WORK, overrides, openRuns: new Set([`${id(1)}:0:tools`]) });
    expect(opened[0].work.get(id(1))?.spans[0].run?.open).toBe(true);
    expect(opened[1].work).toBe(after[1].work);
    const hit = layoutBlocks(before, blocks, { ...WORK, activeKey: `${id(1)}:1` });
    expect(hit[0].work).not.toBe(before[0].work);
    expect(hit[1].work).toBe(before[1].work);
  });

  it("end before the turn a line stands before, in that block only", () => {
    const { blocks } = groupTurns([mkTurn(0), asst(1, [tool("a"), tool("b")]), asst(2, [tool("c"), tool("d")]), mkTurn(3), asst(4, [tool("e"), tool("f")])]);
    const before = layoutBlocks([], blocks, WORK);
    expect(before[0].work.get(id(2))?.covered).toBe(true);
    const parted = layoutBlocks(before, blocks, { ...WORK, breakAt: id(2) });
    expect(parted[0].work.get(id(1))?.spans.map((s) => s.run?.tools)).toEqual([2]);
    expect(parted[0].work.get(id(2))).toMatchObject({ covered: false, spans: [{ run: { tools: 2 } }] });
    expect(parted[1].work).toBe(before[1].work);
    expect(layoutBlocks(parted, blocks, WORK)[0].work.get(id(2))?.covered).toBe(true);
  });

  it("do not go from what was left behind into what goes on", () => {
    const { blocks } = groupTurns([mkTurn(0), asst(1, [tool("a"), tool("b")]), asst(2, [tool("c"), tool("d")]), mkTurn(3), asst(4, [tool("e"), tool("f")])]);
    const before = layoutBlocks([], blocks, WORK);
    const parted = layoutBlocks(before, blocks, { ...WORK, breaks: new Set([id(2)]) });
    expect(parted[0].work.get(id(2))).toMatchObject({ covered: false, spans: [{ run: { tools: 2 } }] });
    expect(parted[1].work).toBe(before[1].work);
    expect(layoutBlocks(parted, blocks, WORK)[0].work.get(id(2))?.covered).toBe(true);
  });

  it("follow a turn that changed, and are none with the work fold off", () => {
    const before = lay(ts);
    const grown = [...ts.slice(0, 3), asst(3, [tool("c"), tool("d"), tool("e")])];
    const after = layoutBlocks(before, groupTurns(grown).blocks, WORK);
    expect(after[1].work.get(id(3))?.spans[0].run?.tools).toBe(3);
    expect(layoutBlocks(after, groupTurns(grown).blocks, { ...WORK, on: false }).every((l) => l.work.size === 0)).toBe(true);
  });
});

describe("the rows that are mounted", () => {
  const { rows } = draw(turns(0, 600, [0]));
  const held = (list: number[]): number => list.reduce((n, i) => n + rows[i].turns.length, 0);

  it("are the ones in view and enough turns on both sides, whatever the rows' lengths", () => {
    const list = mountedRows(rows, 20, 21);
    expect(list).toEqual([18, 19, 20, 21, 22, 23]);
    expect(held(list)).toBeLessThanOrEqual(held([20, 21]) + 2 * (OVERSCAN_TURNS + ROW_TURNS));
    // Short rows: as many as it takes.
    const pairs = draw(turns(0, 100, Array.from({ length: 50 }, (_, i) => i * 2))).rows;
    expect(mountedRows(pairs, 20, 20)).toEqual(Array.from({ length: 13 }, (_, i) => 14 + i));
  });

  it("stop at the ends, and take in what must stay mounted, once and in order", () => {
    expect(mountedRows(rows, 0, 0)[0]).toBe(0);
    expect(mountedRows(rows, rows.length - 1, rows.length - 1).at(-1)).toBe(rows.length - 1);
    expect(
      mountedRows(rows, 20, 20, [
        [2, 4],
        [21, 21],
      ]),
    ).toEqual([2, 3, 4, 18, 19, 20, 21, 22]);
  });
});

describe("a held selection", () => {
  it("keeps the turns its blocks had, and lets older turns join a block whose prompt is not loaded", () => {
    const held = groupTurns(turns(20, 30)).blocks;
    const grown = [...turns(20, 29), asst(29, [prose("longer now")]), asst(30)];
    expect(withHeld(groupTurns(grown).blocks, held)).toEqual(held);
    const [b] = withHeld(groupTurns([mkTurn(10), ...turns(11, 20), ...grown]).blocks, held);
    expect(b.human?.id).toBe(id(10));
    expect(b.assistants.map((t) => t.id)).toEqual(Array.from({ length: 19 }, (_, i) => id(11 + i)));
    expect(b.assistants.at(-1)).toBe(held[0].assistants.at(-1));
  });

  it("leaves every other block alone", () => {
    const { blocks } = groupTurns(turns(0, 6, [0, 2, 4]));
    const out = withHeld(blocks, [{ ...blocks[1], assistants: [] }]);
    expect(out[0]).toBe(blocks[0]);
    expect(out[1].assistants).toEqual([]);
    expect(out[2]).toBe(blocks[2]);
  });
});

describe("a remembered place", () => {
  const long = draw(turns(0, 600, [0]));
  const at = (o: Partial<ConvPlace>): ConvPlace => ({ turnId: id(0), ordinal: 0, path: [], above: 0, gap: 0, ...o });

  it("is found by its turn", () => {
    expect(openingPlace(at({ at: id(480), path: [2, 1], above: 0.25 }), long)).toEqual({ key: id(480), path: [2, 1], above: 0.25, gap: 0 });
  });

  it("without a turn it counts the exchange's turns, as the path did when places were kept by exchange", () => {
    expect(openingPlace(at({ path: [480, 2, 1], above: 0.25 }), long)).toEqual({ key: id(480), path: [2, 1], above: 0.25, gap: 0 });
    expect(openingPlace(at({ gap: 12 }), long)).toEqual({ key: id(0), path: [], above: 0, gap: 12 });
    // The turns drawn, not the ones folded away.
    const folded = draw([mkTurn(0), asst(1, [tool("a")]), asst(2, [tool("b")]), asst(3)]);
    expect(openingPlace(at({ path: [2] }), folded)?.key).toBe(id(3));
    // Fewer turns than it counted: the exchange's start.
    expect(openingPlace(at({ path: [9, 1], above: 0.5 }), folded)).toEqual({ key: id(0), path: [], above: 0, gap: 0 });
  });

  it("in a turn that is folded into a run now is at the run's row; in an exchange that is not loaded it is nowhere", () => {
    const folded = draw([mkTurn(0), asst(1, [tool("a")]), asst(2, [tool("b")]), asst(3)]);
    expect(openingPlace(at({ at: id(2), path: [1], above: 0.5 }), folded)).toEqual({ key: id(1), path: [], above: 0, gap: 0 });
    expect(openingPlace(at({ turnId: "gone", at: "gone too" }), folded)).toBeNull();
  });
});

describe("what stays still when older turns load above", () => {
  const work = (d: Drawn, n: number) => d.rows[d.rowOf.get(id(n))!].work.get(id(n));

  it("is the element at the edge", () => {
    const before = draw(turns(20, 40));
    const place = { key: id(22), path: [1], above: 0.5, gap: 0 };
    const edge = [
      { key: id(22), top: -30, work: work(before, 22), place },
      { key: id(23), top: 20, work: work(before, 23) },
    ];
    expect(keptPlace(edge, draw(turns(0, 40, [0])))).toBe(place);
    expect(keptPlace([], before)).toBeNull();
  });

  it("is the next turn that looks the same, when the run at the edge begins higher up now", () => {
    const tail = [asst(20, [tool("c"), tool("d")]), asst(21, [tool("e")]), asst(22), asst(23)];
    const before = draw(tail);
    const after = draw([mkTurn(18), asst(19, [tool("b")]), ...tail]);
    const edge = [
      { key: id(20), top: 5, work: work(before, 20), place: { key: id(20), path: [], above: 0, gap: 5 } },
      { key: id(22), top: 45, work: work(before, 22) },
    ];
    expect(keptPlace(edge, after)).toEqual({ key: id(22), path: [], above: 0, gap: 45 });
    // Nothing else in view: the row of the run it went into.
    expect(keptPlace(edge.slice(0, 1), after)).toEqual({ key: id(19), path: [], above: 0, gap: 5 });
  });
});
