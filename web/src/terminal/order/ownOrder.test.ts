import { beforeEach, describe, expect, it } from "vitest";
import { decodeTermRow, type TermRow } from "../../api/terms";
import { orderInGroup } from "../groups/groupPlace";
import { groupHub } from "../hub/hubGroups";
import { groupSheet, heldRows } from "../hub/switchModel";
import { mkTerm, ordered } from "../hub/switchTestKit";
import { needsYouIds, type HubRow, type WholeTermRow } from "../hub/termHub";
import { resetSeatsForTest } from "./openSeats";
import { afterMove, blockOf, stepBy, stepNextTo, stepToTop } from "./ownOrder";

const ids = (rows: readonly HubRow[]): string[] => rows.map((r) => r.term.id);

/** A terminal of project p in a block nobody moved, the `n`th to start. */
const free = (id: string, n: number, o: Partial<WholeTermRow> = {}): WholeTermRow =>
  mkTerm(id, { cwd: "/w/p", started_unix: n * 100, order_id: n, order_since_unix: n * 100, order_fixed: false, ...o });
/** The same in one that stands still, at the place `at`. */
const still = (id: string, n: number, at: number | undefined, o: Partial<WholeTermRow> = {}): WholeTermRow =>
  free(id, n, { order_fixed: true, order_at: at, ...o });

beforeEach(resetSeatsForTest);

describe("a block that stands still", () => {
  const rows = [still("a", 1, 4), still("b", 2, 0), still("c", 3, 2)];

  it("keeps its order whatever its terminals do", () => {
    expect(ids(ordered(rows))).toEqual(["b", "c", "a"]);
    const busy = [{ ...rows[0], blocked: true }, { ...rows[1], pinned: false }, { ...rows[2], state: "working" as const, pinned: true }];
    expect(ids(ordered(busy))).toEqual(["b", "c", "a"]);
    const g = groupSheet(ordered(busy), "p");
    expect(ids(g.thisProject)).toEqual(["b", "c", "a"]);
  });

  it("puts a new terminal at the end", () => {
    expect(ids(ordered([...rows, still("n", 9, undefined)]))).toEqual(["b", "c", "a", "n"]);
  });

  it("still says who needs you, the oldest first, whatever the order is", () => {
    const asks = [still("a", 1, 4, { blocked: true }), still("b", 2, 0, { blocked: true })];
    expect(needsYouIds(ordered(asks))).toEqual(["a", "b"]);
  });

  it("leads a list that has other blocks too, and a question elsewhere does not push it down", () => {
    const other = mkTerm("x", { cwd: "/w/q", blocked: true, order_fixed: false });
    expect(ids(groupSheet(ordered([...rows, other]), null).everywhere)).toEqual(["b", "c", "a", "x"]);
  });

  it("has the same order in a named group and on the page", () => {
    const group = { group: "g1", group_name: "Fonts" };
    const named = ordered(rows.map((r) => ({ ...r, ...group, pinned: r.id === "a" })));
    expect(ids(orderInGroup(named))).toEqual(["b", "c", "a"]);
    expect(ids(groupHub(named)[0].live)).toEqual(["b", "c", "a"]);
    expect(ids(groupHub(ordered(rows))[0].live)).toEqual(["b", "c", "a"]);
  });
});

describe("a terminal that is started again", () => {
  it("stands where the one before it stood, in a block nobody moved too", () => {
    const before = [free("a", 1), free("b", 2), free("c", 3)];
    expect(ids(ordered(before))).toEqual(["c", "b", "a"]);
    const again = [free("a", 1), free("c", 3), free("b2", 2, { started_unix: 9_000 })];
    expect(ids(ordered(again))).toEqual(["c", "b2", "a"]);
    expect(ids(groupHub(ordered(again))[0].live)).toEqual(["c", "b2", "a"]);
  });

  it("does not make its project the newest of the page", () => {
    const other = mkTerm("x", { cwd: "/w/q", started_unix: 500 });
    const again = free("b2", 2, { started_unix: 9_000 });
    expect(groupHub(ordered([other, again])).map((g) => g.project)).toEqual(["q", "p"]);
  });

  it("keeps its seat among the open ones", () => {
    const first = ordered([free("a", 1), free("b", 2), free("c", 3)]);
    expect(ids(heldRows(first, ["b", "a", "c"]))).toEqual(["b", "a", "c"]);
    // The new terminal is opened last; then the old one is let go of.
    const again = ordered([free("a", 1), free("b2", 2, { started_unix: 9_000 }), free("c", 3)]);
    expect(ids(heldRows(again, ["a", "c", "b2"]))).toEqual(["b2", "a", "c"]);
  });

  it("is in opening order with a daemon that does not say what goes on from what", () => {
    const rows = ordered([mkTerm("a"), mkTerm("b")]);
    expect(ids(heldRows(rows, ["b", "a"]))).toEqual(["b", "a"]);
    expect(ids(heldRows(rows, ["a", "b"]))).toEqual(["a", "b"]);
  });
});

describe("a move", () => {
  const rows = ordered([free("a", 1), free("b", 2), free("c", 3)]); // c b a

  it("names the row it goes next to, and every row of the block as it is shown", () => {
    const shown = ["c", "b", "a"].map((term) => ({ term, block: "project:p" }));
    expect(stepBy(rows, rows, "a", -1)).toEqual({ ask: { term: "a", after: "c", rows: shown }, place: 2, of: 3 });
    expect(stepBy(rows, rows, "b", -1)?.ask).toEqual({ term: "b", before: "c", rows: shown });
    expect(stepBy(rows, rows, "b", 1)?.ask.after).toBe("a");
    expect(stepToTop(rows, rows, "a")?.ask.before).toBe("c");
  });

  it("ends at the ends of the list, and a drop where the row is does nothing", () => {
    expect(stepBy(rows, rows, "c", -1)).toBeNull();
    expect(stepBy(rows, rows, "a", 1)).toBeNull();
    expect(stepNextTo(rows, rows, "b", "c", "after")).toBeNull();
    expect(stepNextTo(rows, rows, "b", "a", "before")).toBeNull();
    expect(stepNextTo(rows, rows, "c", "a", "after")?.ask.after).toBe("a");
  });

  it("leaves the rest of the block where it was when the list shows a part of it", () => {
    // Open holds a and c, in the order they were opened; b is in another list.
    const open = [rows[2], rows[0]]; // a c
    const step = stepBy(open, rows, "c", -1);
    expect(step?.ask.before).toBe("a");
    expect(step?.ask.rows.map((r) => r.term)).toEqual(["a", "b", "c"]);
  });

  it("is not offered by an older daemon, nor for an ended terminal", () => {
    const old = ordered([mkTerm("x", { cwd: "/w/p" }), mkTerm("y", { cwd: "/w/p" })]);
    expect(stepBy(old, old, "y", -1)).toBeNull();
    const over = ordered([free("x", 1), free("y", 2, { pane_dead: true })]);
    expect(stepBy(over, over, "y", -1)).toBeNull();
  });

  it("shows at once what the daemon will say", () => {
    const terms: TermRow[] = rows.map((r) => r.term);
    const step = stepBy(rows, rows, "a", -1);
    const after = afterMove(terms, step!.ask) as WholeTermRow[];
    expect(ids(ordered(after))).toEqual(["c", "a", "b"]);
    // A second one, made on what is shown by then, with a new terminal at the end.
    const next = ordered([...after, still("n", 9, undefined)]);
    const again = afterMove(next.map((r) => r.term), stepBy(next, next, "n", -1)!.ask) as WholeTermRow[];
    expect(ids(ordered(again))).toEqual(["c", "a", "n", "b"]);
  });
});

it("a block has the name the daemon gives it", () => {
  // The same cases as in terminal/order/tests.rs of the daemon.
  const of = (o: Partial<WholeTermRow>): string | null => blockOf(ordered([mkTerm("a", { cwd: "", ...o })])[0]);
  expect(of({ project: "kb" })).toBe("project:kb");
  expect(of({ cwd: "/work/notes/" })).toBe("project:notes");
  expect(of({})).toBeNull();
  expect(of({ project: "kb", group: "g-1", group_name: "Fonts" })).toBe("group:g-1");
  expect(of({ project: "kb", group: "g-1", group_name: "Fonts", group_alone: true })).toBe("project:kb");
});

it("the list says the order, or none of it", () => {
  const row = { id: "a", order_id: 3, order_since_unix: 50, order_at: 0, order_fixed: true };
  expect(decodeTermRow(row)).toMatchObject({ order_id: 3, order_since_unix: 50, order_at: 0, order_fixed: true });
  const none = decodeTermRow({ id: "a", order_id: 3, order_at: -1 });
  expect(none).not.toHaveProperty("order_id");
  expect(none).not.toHaveProperty("order_at");
});
