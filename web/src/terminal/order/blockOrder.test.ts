// A whole project or named group in the operator's own order: every list goes through them in the same one.
import { describe, expect, it } from "vitest";
import { decodeTermRow, type TermRow } from "../../api/terms";
import { columnBlocks, columnOrder } from "../hub/columnOrder";
import { groupHub } from "../hub/hubGroups";
import { groupSheet, heldRows, stepTerm } from "../hub/switchModel";
import { mkTerm, ordered } from "../hub/switchTestKit";
import type { HubRow, WholeTermRow } from "../hub/termHub";
import { holdOrder } from "../switcher/jumpRows";
import { nextId } from "../switcher/switcherKeys";
import { buildSwitcher } from "../switcher/switcherModel";
import { afterBlockMove, movableBlocks, stepBlock, stepBlockTo } from "./blockOrder";
import { afterMove, stepBy } from "./ownOrder";

const ids = (rows: readonly HubRow[]): string[] => rows.map((r) => r.term.id);
const at = (id: string, project: string, n: number, o: Partial<WholeTermRow> = {}): WholeTermRow =>
  mkTerm(id, { cwd: `/w/${project}`, started_unix: n * 100, order_id: n, order_since_unix: n * 100, order_fixed: false, ...o });
const FONTS = { group: "g-1", group_name: "Fonts" };

/** A group and three projects; a2 stands in a copy of the folder of alpha. */
const TERMS: TermRow[] = [
  at("a", "alpha", 1),
  at("a2", "alpha-copy", 2, { project: "alpha" }),
  at("b", "beta", 3),
  at("c", "gamma", 4),
  at("f", "beta", 5, FONTS),
];
const column = (terms: readonly TermRow[]): string[] => columnBlocks(ordered([...terms])).map((b) => b.key);
const page = (terms: readonly TermRow[]): string[] => groupHub(ordered([...terms])).map((g) => g.key);

/** `block` one up or down in the column, as the list says it afterwards. */
function moved(terms: readonly TermRow[], block: string, ...dirs: (1 | -1)[]): TermRow[] {
  return dirs.reduce<TermRow[]>(
    (now, dir) => {
      const keys = column(now);
      return afterBlockMove(now, stepBlock(keys, keys, block, dir)!.ask);
    },
    [...terms],
  );
}

describe("a moved project", () => {
  it("changes nothing until one is moved: the groups, then the projects, by name", () => {
    expect(column(TERMS)).toEqual(["group:g-1", "project:alpha", "project:beta", "project:gamma"]);
  });

  it("takes its terminals along, those of its working copies too, and may stand before a group", () => {
    const now = moved(TERMS, "project:alpha", -1);
    expect(column(now)).toEqual(["project:alpha", "group:g-1", "project:beta", "project:gamma"]);
    expect(ids(columnOrder(ordered(now)))).toEqual(["a", "a2", "f", "b", "c"]);
  });

  it("is the same on every list: the column, the page, the numbers, the keys and the phone's sheet", () => {
    const now = moved(TERMS, "project:gamma", -1, -1, -1);
    const want = ["project:gamma", "group:g-1", "project:alpha", "project:beta"];
    expect(column(now)).toEqual(want);
    expect(page(now)).toEqual(want);
    const order = ["c", "f", "a", "a2", "b"];
    const rows = ordered(now);
    const model = buildSwitcher(now, [], { labels: {}, pins: new Set() }, {}, "f", ["b", "a", "c"]);
    expect([...(holdOrder(null, model.groups)?.numbers.keys() ?? [])]).toEqual(order);
    order.forEach((id, i) => {
      const next = order[(i + 1) % order.length];
      expect(nextId(model.flat, id, 1)).toBe(next);
      expect(stepTerm(rows, id, 1, "live")).toBe(next);
      expect(stepTerm(rows, next, -1, "live")).toBe(id);
    });
    expect(groupSheet(rows, "beta", "g-1").everywhere.map((r) => r.project)).toEqual(["gamma", "alpha", "alpha", "beta"]);
    expect(ids(heldRows(rows, ["b", "a", "c"]))).toEqual(["c", "a", "b"]);
    expect(model.sheet.held.map((r) => r.id)).toEqual(["c", "a", "b"]);
  });

  it("stays where it is whatever its terminals do, on the page too", () => {
    const now = moved(TERMS, "project:gamma", -1);
    const want = column(now);
    const busy = now.map((t) => (t.id === "b" ? { ...t, blocked: true, pinned: true } : t.id === "a" ? { ...t, state: "working" as const } : t));
    expect(column(busy)).toEqual(want);
    expect(page(busy)).toEqual(want);
    // Ended ones only: the page still has the heading, in its place.
    const over = now.map((t) => (t.id === "c" ? { ...t, pane_dead: true } : t));
    expect(page(over)).toEqual(want);
  });

  it("goes back to its place when it has a terminal again, and a new one is at the end", () => {
    const now = moved(TERMS, "project:gamma", -1, -1);
    const without = now.filter((t) => t.id !== "c");
    expect(column(without)).toEqual(["group:g-1", "project:alpha", "project:beta"]);
    expect(column([...without, now.find((t) => t.id === "c")!])).toEqual(column(now));
    // `aaa` has no place in the list yet.
    expect(column([...now, at("n", "aaa", 9)])).toEqual([...column(now), "project:aaa"]);
  });

  it("does not change the order of the rows in it, nor does a row that is moved change the blocks", () => {
    const now = moved(TERMS, "project:alpha", 1);
    const rows = ordered(now);
    const step = stepBy(columnBlocks(rows).find((b) => b.name === "alpha")!.rows, rows, "a2", -1);
    const after = afterMove(now, step!.ask);
    expect(column(after)).toEqual(column(now));
    expect(ids(columnOrder(ordered(after)))).toEqual(["f", "b", "a2", "a", "c"]);
  });

  it("a row still drawn under its old heading does not say where that one stands", () => {
    const now = ordered(moved(TERMS, "project:gamma", -1));
    // f went to the group; the list still draws it under beta, where b is.
    const held = now.map((r) => (r.term.id === "f" ? { ...r, placeId: null, placeName: null } : r));
    expect(columnBlocks(held).map((b) => b.key)).toEqual(["project:alpha", "project:gamma", "project:beta"]);
  });
});

describe("what a move asks for", () => {
  const keys = ["group:g-1", "project:a", "project:b", "project:c"];

  it("names the neighbour, and every block as it is shown", () => {
    expect(stepBlock(keys, keys, "project:b", -1)).toEqual({
      ask: { block: "project:b", after: "group:g-1", blocks: keys },
      place: 2,
      of: 4,
    });
    expect(stepBlock(keys, keys, "project:a", -1)?.ask).toMatchObject({ before: "group:g-1" });
    expect(stepBlockTo(keys, keys, "group:g-1", "project:c", "after")?.ask).toEqual({ block: "group:g-1", after: "project:c", blocks: keys });
  });

  it("ends at the ends, and a drop where it is does nothing", () => {
    expect(stepBlock(keys, keys, "group:g-1", -1)).toBeNull();
    expect(stepBlock(keys, keys, "project:c", 1)).toBeNull();
    expect(stepBlockTo(keys, keys, "project:a", "group:g-1", "after")).toBeNull();
    expect(stepBlockTo(keys, keys, "project:a", "project:b", "before")).toBeNull();
    expect(stepBlockTo(keys, keys, "project:a", "project:a", "after")).toBeNull();
  });

  it("names those a filter hides too, where they are", () => {
    const step = stepBlock(["project:a", "project:c"], keys, "project:c", -1);
    expect(step).toEqual({ ask: { block: "project:c", before: "project:a", blocks: keys }, place: 1, of: 2 });
  });

  it("is offered only by a daemon that keeps an order, and for a block it knows", () => {
    expect([...movableBlocks(ordered(TERMS))].sort()).toEqual(["group:g-1", "project:alpha", "project:beta", "project:gamma"]);
    expect(movableBlocks(ordered([mkTerm("x", { cwd: "/w/p" })])).size).toBe(0);
    // One that does not answer, and nobody knows its folder.
    expect(movableBlocks(ordered([at("x", "p", 1, { cwd: "", stale: true })])).size).toBe(0);
  });
});

it("two moves made on the same list are both kept", () => {
  const keys = column(TERMS);
  const one = afterBlockMove(TERMS, stepBlockTo(keys, keys, "project:gamma", "group:g-1", "before")!.ask);
  const both = afterBlockMove(one, stepBlockTo(keys, keys, "project:alpha", "project:beta", "after")!.ask);
  expect(column(both)).toEqual(["project:gamma", "group:g-1", "project:beta", "project:alpha"]);
});

it("the list says the place of the block, or nothing", () => {
  expect(decodeTermRow({ id: "a", order_fixed: false, order_block: 0 })).toMatchObject({ order_block: 0 });
  expect(decodeTermRow({ id: "a", order_fixed: false, order_block: -1 })).not.toHaveProperty("order_block");
  expect(decodeTermRow({ id: "a", order_block: 2 })).not.toHaveProperty("order_block");
});
