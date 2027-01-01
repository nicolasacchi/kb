// The order beside an open terminal: nothing moves a row but the operator, so the keys walk through all of them.
import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import { afterMove, stepBy } from "../order/ownOrder";
import { nextId } from "../switcher/switcherKeys";
import { buildSwitcher } from "../switcher/switcherModel";
import { columnBlocks, columnOrder } from "./columnOrder";
import { mkTerm, ordered } from "./switchTestKit";
import { stepTerm } from "./switchModel";
import type { HubRow, WholeTermRow } from "./termHub";

const ids = (rows: readonly HubRow[]): string[] => rows.map((r) => r.term.id);
const column = (terms: TermRow[]): string[] => ids(columnOrder(ordered(terms)));

/** The `n`th terminal to start, as a daemon that keeps an order lists it. */
const at = (id: string, project: string, n: number, o: Partial<WholeTermRow> = {}): WholeTermRow =>
  mkTerm(id, { cwd: `/w/${project}`, started_unix: n * 100, order_id: n, order_since_unix: n * 100, order_fixed: false, ...o });
const THREE = [at("a", "p1", 3), at("b", "p2", 1), at("c", "p3", 2)];

/**
 * Where `steps` steps lead. Each terminal is opened and so held by the tab, as in the browser: what is open is an
 * input of the next step. `alt`: the Alt chord; else `[` and `]`.
 */
function walk(terms: TermRow[], from: string, dir: 1 | -1, steps: number, alt: boolean): string[] {
  const held = [from];
  const out: string[] = [];
  for (let cur = from, i = 0; i < steps; i += 1) {
    const model = buildSwitcher(terms, [], { labels: {}, pins: new Set() }, {}, cur, held);
    const to = alt ? nextId(model.flat, cur, dir) : stepTerm(ordered(terms), cur, dir, "live");
    if (to === null) break;
    cur = to;
    if (!held.includes(to)) held.push(to);
    out.push(to);
  }
  return out;
}

const KEYS = [
  ["Alt with the arrows", true],
  ["the brackets", false],
] as const;

describe.each(KEYS)("%s reach every terminal, each opened on the way", (_name, alt) => {
  it("three terminals of three projects, down and up", () => {
    expect(walk(THREE, "a", 1, 6, alt)).toEqual(["b", "c", "a", "b", "c", "a"]);
    expect(walk(THREE, "a", -1, 6, alt)).toEqual(["c", "b", "a", "c", "b", "a"]);
  });

  it("the same while one of them needs him, whichever it is", () => {
    for (const id of ["a", "b", "c"]) {
      const asks = THREE.map((t) => (t.id === id ? { ...t, blocked: true } : t));
      expect(walk(asks, "a", 1, 3, alt), id).toEqual(["b", "c", "a"]);
      expect(walk(asks, "a", -1, 3, alt), id).toEqual(["c", "b", "a"]);
    }
  });

  it("the same after one was started again, which has the place of the one before it", () => {
    const again = [at("a", "p1", 1), at("b2", "p1", 2, { started_unix: 9_000 }), at("b", "p1", 2, { pane_dead: true }), at("c", "p1", 3)];
    expect(walk(again, "a", 1, 3, alt)).toEqual(["b2", "c", "a"]);
    expect(walk(again, "a", -1, 3, alt)).toEqual(["c", "b2", "a"]);
  });

  it("the same with an older daemon, which keeps no order", () => {
    const old = THREE.map((t) => mkTerm(t.id, { cwd: "/w/p", started_unix: t.started_unix }));
    expect(walk(old, "b", 1, 3, alt)).toEqual(["c", "a", "b"]);
    expect(walk(old, "b", -1, 3, alt)).toEqual(["a", "c", "b"]);
  });

  it("one terminal leads nowhere", () => expect(walk([THREE[0]], "a", 1, 3, alt)).toEqual([]));
});

describe("the column's order", () => {
  const rows = [at("a", "p", 1), at("b", "p", 2), at("c", "p", 3)];

  it("is by start, the oldest first, and a new one is at the end", () => {
    expect(column([rows[2], rows[0], rows[1]])).toEqual(["a", "b", "c"]);
    expect(column([at("n", "p", 9), ...rows])).toEqual(["a", "b", "c", "n"]);
  });

  it("stays when one asks, works, stalls, is pinned or gets a session", () => {
    const changes: Partial<WholeTermRow>[] = [
      { blocked: true },
      { state: "working" },
      { state: "stalled" },
      { pinned: true },
      { session_id: null },
      { label: "A name" },
    ];
    for (const change of changes) {
      for (const id of ["a", "b", "c"]) {
        expect(column(rows.map((t) => (t.id === id ? { ...t, ...change } : t))), `${id} ${JSON.stringify(change)}`).toEqual(["a", "b", "c"]);
      }
    }
  });

  it("changes by his move alone, also the first one in a block, and nothing undoes it", () => {
    const shown = ordered(rows);
    const step = stepBy(columnOrder(shown), shown, "c", -1);
    const moved = afterMove(rows, step!.ask);
    expect(column(moved)).toEqual(["a", "c", "b"]);
    expect(column(moved.map((t) => (t.id === "b" ? { ...t, blocked: true, pinned: true } : t)))).toEqual(["a", "c", "b"]);
    // Started again it is the same chain; a new terminal has no place yet.
    const later = moved.map((t) => (t.id === "a" ? { ...t, id: "a2", started_unix: 9_000 } : t));
    expect(column([...later, at("n", "p", 9, { order_fixed: true })])).toEqual(["a2", "c", "b", "n"]);
  });

  it("has the named groups first, then the projects, each by name, whatever is in them", () => {
    const g = (id: string, name: string): Partial<WholeTermRow> => ({ group: id, group_name: name });
    const blocks = columnBlocks(
      ordered([
        at("a", "zeta", 1, { blocked: true }),
        at("b", "Alpha", 9),
        at("c", "alpha-two", 2, { state: "working" }),
        at("d", "zeta", 3, g("g2", "Fonts")),
        at("e", "Alpha", 4, g("g1", "exams")),
        at("f", "zeta", 5, { ...g("g3", "Alone"), group_alone: true }),
        at("x", "gone", 6, { pane_dead: true }),
        at("y", "gone", 7, { stale: true }),
      ]),
    );
    expect(blocks.map((b) => [b.name, b.named, ids(b.rows)])).toEqual([
      ["exams", "g1", ["e"]],
      ["Fonts", "g2", ["d"]],
      ["Alpha", null, ["b"]],
      ["alpha-two", null, ["c"]],
      ["zeta", null, ["a", "f"]],
    ]);
    expect(new Set(blocks.map((b) => b.key)).size).toBe(5);
  });

  it("a group called like a project is a block of its own", () => {
    const blocks = columnBlocks(ordered([at("a", "p", 1), at("b", "q", 2, { group: "p", group_name: "p" })]));
    expect(blocks.map((b) => ids(b.rows))).toEqual([["b"], ["a"]]);
    expect(blocks[0].key).not.toBe(blocks[1].key);
  });
});
