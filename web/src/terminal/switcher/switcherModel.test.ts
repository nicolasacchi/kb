import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { joinHub, needsYouIds, orderHub, type HubPrefs } from "../hub/termHub";
import { buildSwitcher } from "./switcherModel";

function term(id: string, o: Partial<TermRow> = {}): TermRow {
  return {
    id,
    harness: "claude",
    cwd: `/work/${id}`,
    started_unix: 1000,
    resume_sid: null,
    pane_pid: 1,
    cols: 80,
    rows: 24,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: null,
    conf_version: 1,
    anchor_pid: null,
    stale: false,
    session_id: `s-${id}`,
    state: null,
    blocked: false,
    ...o,
  };
}

const NO_PREFS: HubPrefs = { labels: {}, pins: new Set() };
const live: LiveStatusRow[] = [];

describe("buildSwitcher", () => {
  const terms = [
    term("a", { cwd: "/work/p", started_unix: 10 }),
    term("b", { cwd: "/work/p", started_unix: 20 }),
    term("c", { cwd: "/work/q", started_unix: 30 }),
    term("d", { cwd: "/work/p", started_unix: 40, pane_dead: true }),
  ];

  it("names and orders rows by the server's label and pin", () => {
    const shared = terms.map((t) => ({ ...t, label: t.id === "a" ? "release" : null, pinned: t.id === "a", title: null }));
    const m = buildSwitcher(shared, live, { labels: { a: "local" }, pins: new Set() }, {}, "c");
    expect(m.flat.map((r) => [r.id, r.title === "local", r.hub.pinned])).toEqual([
      ["a", false, true],
      ["b", false, false],
      ["c", false, false],
    ]);
    expect(m.flat[0].title).toBe("release");
  });

  it("lists the blocks of the column, and for the phone's sheet the open terminal's project first", () => {
    const m = buildSwitcher(terms, live, NO_PREFS, {}, "c");
    expect(m.groups.map((g) => [g.label, g.rows.map((r) => r.id)])).toEqual([
      ["p", ["a", "b"]],
      ["q", ["c"]],
    ]);
    expect(m.flat.map((r) => r.id)).toEqual(["a", "b", "c"]);
    expect(m.sheet.groups.map((g) => [g.key, g.label, g.rows.map((r) => r.id)])).toEqual([
      ["project", "This project", ["c"]],
      ["everywhere", "Everywhere", ["b", "a"]],
    ]);
    expect(m.count).toBe(3);
  });

  it("a terminal whose holder does not answer is not live: not listed, not counted, not a needs-you", () => {
    const t = [
      ...terms,
      term("gone", { cwd: "/work/p", started_unix: 50, stale: true, state: "working" }),
      term("gone-asking", { cwd: "/work/q", started_unix: 5, stale: true, blocked: true }),
    ];
    const m = buildSwitcher(t, live, NO_PREFS, {}, "a");
    expect(m.flat.map((r) => r.id)).toEqual(["a", "b", "c"]);
    expect(m.sheet.groups.flatMap((g) => g.rows.map((r) => r.id))).toEqual(["b", "a", "c"]);
    expect(m.count).toBe(3);
    expect(m.needs).toBe(0);
    // Open on the stale terminal itself: its project still decides the sheet's grouping, and it is not a row.
    const open = buildSwitcher(t, live, NO_PREFS, {}, "gone");
    expect(open.sheet.groups.map((g) => [g.key, g.rows.map((r) => r.id)])).toEqual([
      ["project", ["b", "a"]],
      ["everywhere", ["c"]],
    ]);
    expect(open.flat.some((r) => r.current)).toBe(false);
  });

  it("a needs-you row keeps its place and leads its group in the sheet alone; it is counted", () => {
    const t = [...terms.slice(0, 3)];
    t[1] = term("b", { cwd: "/work/p", started_unix: 5_000, blocked: true });
    t.push(term("d", { cwd: "/work/p", started_unix: 6_000, state: "working" }));
    const m = buildSwitcher(t, live, NO_PREFS, {}, "a");
    expect(m.groups[0].rows.map((r) => r.id)).toEqual(["a", "b", "d"]);
    expect(m.sheet.groups[0].rows.map((r) => r.id)).toEqual(["b", "d", "a"]);
    expect(m.groups[0].rows[1]).toMatchObject({ asks: true, finished: false, tier: "needs" });
    expect(m.needs).toBe(1);
  });

  it("each row carries the hub row's run state and its headline (a pin is an order, not a state)", () => {
    const t = [
      term("a", { cwd: "/work/p", started_unix: 10, state: "working" }),
      term("b", { cwd: "/work/p", started_unix: 20, blocked: true }),
      term("c", { cwd: "/work/q", started_unix: 30, session_id: null }),
      term("e", { cwd: "/work/q", started_unix: 40, state: "stalled" }),
    ];
    const rows: LiveStatusRow[] = [
      { session_id: "s-a", state: "working", blocked: false, last_tool: "Bash", since_unix: 5 } as LiveStatusRow,
    ];
    const prefs: HubPrefs = { labels: {}, pins: new Set(["a"]) };
    const m = buildSwitcher(t, rows, prefs, {}, "b");
    const r = (id: string) => m.flat.find((x) => x.id === id)!;
    expect(r("a")).toMatchObject({ tier: "pinned", run: "working", headline: "Last tool started: Bash" });
    expect(r("b")).toMatchObject({ run: "needs", headline: "Waiting for you" });
    expect(r("c")).toMatchObject({ run: "starting" });
    expect(r("e")).toMatchObject({ run: "stalled" });
    for (const row of m.flat) {
      expect(row.run).toBe(row.hub.run);
      expect(row.headline).toBe(row.hub.activity.headline);
    }
  });

  it("an asks mark from the attention store flags the row but never re-sorts or badges", () => {
    const m = buildSwitcher(terms.slice(0, 3), live, NO_PREFS, { c: { asks: true, finishedUnseen: false } }, "a");
    const ref = orderHub(joinHub(terms.slice(0, 3), live, NO_PREFS));
    expect(m.flat.map((r) => r.id).sort()).toEqual(ref.rows.slice(0, ref.endedStart).map((r) => r.term.id).sort());
    expect(m.flat.map((r) => r.id)).toEqual(["a", "b", "c"]);
    expect(m.flat.find((r) => r.id === "c")).toMatchObject({ asks: true, tier: expect.not.stringMatching(/^needs$/) });
    expect(m.needs).toBe(0);
  });

  it("asks beats finished; finished never shows on the current terminal", () => {
    const marks = {
      a: { asks: true, finishedUnseen: true },
      b: { asks: false, finishedUnseen: true },
      c: { asks: false, finishedUnseen: true },
    };
    const m = buildSwitcher(terms.slice(0, 3), live, NO_PREFS, marks, "b");
    const r = (id: string) => m.flat.find((x) => x.id === id);
    expect(r("a")).toMatchObject({ asks: true, finished: false });
    expect(r("b")).toMatchObject({ asks: false, finished: false });
    expect(r("c")).toMatchObject({ asks: false, finished: true });
  });

  it("needs counts tier-needs rows exactly like the hub door badge, current included", () => {
    const t = [term("a", { blocked: true }), term("b")];
    const door = needsYouIds(orderHub(joinHub(t, live, NO_PREFS)).rows).length;
    expect(buildSwitcher(t, live, NO_PREFS, {}, "a").needs).toBe(door);
    expect(buildSwitcher(t, live, NO_PREFS, {}, "b").needs).toBe(door);
    expect(door).toBe(1);
  });

  it("an unknown current id, or none, puts everything of the sheet under Everywhere and leaves the list as it is", () => {
    const here = buildSwitcher(terms, live, NO_PREFS, {}, "a");
    for (const cur of ["zzz", null]) {
      const m = buildSwitcher(terms, live, NO_PREFS, {}, cur);
      expect(m.sheet.groups.map((g) => g.key)).toEqual(["everywhere"]);
      expect(m.flat.every((r) => !r.current)).toBe(true);
      expect(m.flat.map((r) => r.id)).toEqual(here.flat.map((r) => r.id));
    }
  });

  it("the list is by start whatever the rows do; the sheet follows orderHub", () => {
    const many = [
      term("e", { cwd: "/w/x", started_unix: 5 }),
      term("f", { cwd: "/w/x", started_unix: 50, blocked: true }),
      term("g", { cwd: "/w/x", started_unix: 25, state: "working" }),
      term("h", { cwd: "/w/x", started_unix: 99 }),
    ];
    const shuffled = [many[2], many[0], many[3], many[1]];
    const ref = orderHub(joinHub(shuffled, live, NO_PREFS));
    const m = buildSwitcher(shuffled, live, NO_PREFS, {}, "e");
    expect(m.flat.map((r) => r.id)).toEqual(["e", "g", "f", "h"]);
    expect(m.sheet.groups[0].rows.map((r) => r.id)).toEqual(ref.rows.slice(0, ref.endedStart).map((r) => r.term.id));
    expect(m.sheet.groups[0].rows[0].id).toBe("f");
  });

  it("what this tab holds is in the list's order, in the sheet in opening order; it moves no row and changes no count", () => {
    const plain = buildSwitcher(terms, live, NO_PREFS, {}, "a");
    expect([plain.open, plain.sheet.held]).toEqual([[], []]);
    const m = buildSwitcher(terms, live, NO_PREFS, {}, "a", ["c", "d", "gone", "a"]);
    expect(m.open.map((r) => r.id)).toEqual(["a", "c"]);
    expect(m.sheet.held.map((r) => [r.id, r.current, r.run === "ended"])).toEqual([
      ["c", false, false],
      ["d", false, true],
      ["a", true, false],
    ]);
    expect(m.groups).toEqual(plain.groups);
    expect(m.sheet.groups).toEqual(plain.sheet.groups);
    expect(m.flat).toEqual(plain.flat);
    expect(m.count).toBe(plain.count);
  });

  it("empty input yields no groups and zero counts", () => {
    const m = buildSwitcher([], live, NO_PREFS, {}, "a");
    expect(m).toMatchObject({ groups: [], flat: [], count: 0, needs: 0 });
  });
});
