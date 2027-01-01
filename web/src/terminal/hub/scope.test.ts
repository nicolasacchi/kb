// WINDOWS: which terminals a window about one project or one group has, and that no running one is in neither.
import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import { stepBy } from "../order/ownOrder";
import { columnBlocks } from "./columnOrder";
import { elsewhereNeeds, noteProjects, outsideRows, scopeRows, startsDoor } from "./scope";
import { mkLive, mkTerm, ordered } from "./switchTestKit";
import type { HubRow } from "./termHub";

const G = "g_0123456789ab";
const kb = (id: string, o: Partial<TermRow> = {}) => mkTerm(id, { cwd: "/w/kb", project: "kb", ...o } as never);
const ids = (rows: readonly HubRow[]): string[] => rows.map((r) => r.term.id).sort();

const TERMS: TermRow[] = [
  kb("a", { started_unix: 1 }),
  kb("copy", { cwd: "/t/tell", started_unix: 2 }),
  kb("grouped", { group: G, group_name: "Fonts", started_unix: 3 }),
  mkTerm("other", { cwd: "/w/shop", project: "shop", group: G, group_name: "Fonts", started_unix: 4 } as never),
  mkTerm("alone", { cwd: "/w/shop", project: "shop", started_unix: 5, blocked: true } as never),
  kb("gone", { pane_dead: true }),
];

describe("scopeRows", () => {
  const rows = ordered(TERMS);

  it("everything is the array itself", () => {
    expect(scopeRows(rows, null)).toBe(rows);
    expect(outsideRows(rows, rows)).toEqual([]);
  });

  it("a project has its copies, its ended ones and those that stand in a named group, under that heading", () => {
    const inside = scopeRows(rows, { project: "kb" });
    expect(ids(inside)).toEqual(["a", "copy", "gone", "grouped"]);
    expect(columnBlocks(inside).map((b) => [b.name, b.rows.map((r) => r.term.id)])).toEqual([
      ["Fonts", ["grouped"]],
      ["kb", ["a", "copy"]],
    ]);
  });

  it("a name that is no project can be the folder of a copy", () => {
    expect(ids(scopeRows(rows, { project: "tell" }))).toEqual(["copy"]);
    expect(scopeRows(rows, { project: "nothing" })).toEqual([]);
  });

  it("a group has the terminals of every project in it, in one block", () => {
    const inside = scopeRows(rows, { group: G });
    expect(ids(inside)).toEqual(["grouped", "other"]);
    expect(columnBlocks(inside)).toHaveLength(1);
  });

  it("the only terminal of a group an agent made has no heading elsewhere, and is in the group's window", () => {
    const lone = ordered([kb("a", { group: G, group_name: "Fonts", group_alone: true })]);
    expect(lone[0].placeId).toBeNull();
    const inside = scopeRows(lone, { group: G });
    expect(inside[0]).toMatchObject({ placeId: G, placeName: "Fonts" });
    expect(columnBlocks(inside).map((b) => b.name)).toEqual(["Fonts"]);
  });

  it("one that has left stays while its row is held there, and one that came is there at once; one block, one name", () => {
    const [a] = ordered([kb("a", { group: G, group_name: "New name" })]);
    const [b] = ordered([kb("b")]);
    const held = [{ ...a, placeId: null, placeName: null }, { ...b, placeId: G, placeName: "Old name" }];
    const inside = scopeRows(held, { group: G });
    expect(inside.map((r) => [r.placeId, r.placeName])).toEqual([[G, "New name"], [G, "New name"]]);
    expect(columnBlocks(inside)).toHaveLength(1);
  });

  it("a terminal that does not answer stays in the window of the project it had", () => {
    const lost = ordered([mkTerm("lost", { cwd: "", stale: true })]);
    expect(lost[0].project).toBe("Not answering");
    expect(scopeRows(lost, { project: "kb" })).toEqual([]);
    noteProjects(ordered([kb("lost")]));
    noteProjects(lost);
    expect(ids(scopeRows(lost, { project: "kb" }))).toEqual(["lost"]);
  });

  it("from a daemon that names no project and no group, the folder is the project", () => {
    const old = ordered([mkTerm("a", { cwd: "/w/kb" }), mkTerm("b", { cwd: "/w/shop" })]);
    expect(ids(scopeRows(old, { project: "kb" }))).toEqual(["a"]);
    expect(scopeRows(old, { group: G })).toEqual([]);
  });

  it.each([{ project: "kb" }, { project: "zzz" }, { group: G }])("no running terminal is in neither, nor in both: %o", (scope) => {
    const inside = scopeRows(rows, scope);
    const live = rows.filter((r) => r.run !== "ended");
    expect(ids([...inside.filter((r) => r.run !== "ended"), ...outsideRows(rows, inside)])).toEqual(ids(live));
  });
});

describe("elsewhereNeeds", () => {
  it("is who asks, without a snoozed one and without one that is on the page", () => {
    const rows = ordered([kb("a", { blocked: true }), kb("b", { blocked: true }), kb("c", { blocked: true }), kb("d")], [mkLive("s-d")]);
    expect(ids(elsewhereNeeds(rows, new Map(), []))).toEqual(["a", "b", "c"]);
    expect(ids(elsewhereNeeds(rows, new Map([["s-a", 1]]), ["b", null]))).toEqual(["c"]);
    expect(ids(elsewhereNeeds(rows, undefined, []))).toEqual(["a", "b", "c"]);
  });
});

describe("startsDoor", () => {
  const rows = ordered(TERMS);
  it("everything: the terminal the button stood beside", () => {
    expect(startsDoor(null, rows, null)).toBeUndefined();
    expect(startsDoor(null, rows, "a")).toEqual({ term: "a" });
  });
  it("a project's window: the project, not the open terminal, whose folder can be a copy", () => {
    expect(startsDoor({ project: "kb" }, scopeRows(rows, { project: "kb" }), "copy")).toEqual({ project: "kb" });
  });
  it("a group's window: the open terminal when it is inside, else the newest one inside, else nothing", () => {
    const inside = scopeRows(rows, { group: G });
    expect(startsDoor({ group: G }, inside, "grouped")).toEqual({ term: "grouped" });
    expect(startsDoor({ group: G }, inside, "a")).toEqual({ term: "other" });
    expect(startsDoor({ group: G }, [], "a")).toBeUndefined();
  });
});

describe("a move in a window that leaves some terminals out", () => {
  it("names the ones of the same block that are not drawn too, so that they stay where they were", () => {
    const at = (id: string, cwd: string, n: number) => kb(id, { cwd, started_unix: n, order_id: n, order_fixed: true });
    const rows = ordered([at("a", "/t/tell", 1), at("hidden", "/w/kb", 2), at("c", "/t/tell", 3)]);
    const [list] = columnBlocks(scopeRows(rows, { project: "tell" })).map((b) => b.rows);
    expect(ids(list)).toEqual(["a", "c"]);
    const step = stepBy(list, rows, list[1].term.id, -1);
    expect(step?.ask.rows.map((r) => r.term).sort()).toEqual(["a", "c", "hidden"]);
  });
});
