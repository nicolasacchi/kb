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
      ["c", false, false],
      ["a", false, true],
      ["b", false, false],
    ]);
    expect(m.flat[1].title).toBe("release");
  });

  it("groups by the current row's project and excludes ended rows", () => {
    const m = buildSwitcher(terms, live, NO_PREFS, {}, "a");
    expect(m.groups.map((g) => g.key)).toEqual(["project", "everywhere"]);
    expect(m.groups[0].label).toBe("This project");
    expect(m.groups[0].rows.map((r) => r.id)).toEqual(["b", "a"]);
    expect(m.groups[1].label).toBe("Everywhere");
    expect(m.groups[1].rows.map((r) => r.id)).toEqual(["c"]);
    expect(m.flat.map((r) => r.id)).toEqual(["b", "a", "c"]);
    expect(m.count).toBe(3);
  });

  it("a terminal whose holder does not answer is not live: not listed, not counted, not a needs-you", () => {
    const t = [
      ...terms,
      term("gone", { cwd: "/work/p", started_unix: 50, stale: true, state: "working" }),
      term("gone-asking", { cwd: "/work/q", started_unix: 5, stale: true, blocked: true }),
    ];
    const m = buildSwitcher(t, live, NO_PREFS, {}, "a");
    expect(m.flat.map((r) => r.id)).toEqual(["b", "a", "c"]);
    expect(m.groups.flatMap((g) => g.rows.map((r) => r.id))).toEqual(["b", "a", "c"]);
    expect(m.count).toBe(3);
    expect(m.needs).toBe(0);
    // Open on the stale terminal itself: its project still decides the grouping, and it is not a row.
    const open = buildSwitcher(t, live, NO_PREFS, {}, "gone");
    expect(open.groups.map((g) => [g.key, g.rows.map((r) => r.id)])).toEqual([
      ["project", ["b", "a"]],
      ["everywhere", ["c"]],
    ]);
    expect(open.flat.some((r) => r.current)).toBe(false);
  });

  it("puts the needs-you row first inside its group and counts it", () => {
    const t = [...terms.slice(0, 3)];
    t[0] = term("a", { cwd: "/work/p", started_unix: 10, blocked: true });
    const m = buildSwitcher(t, live, NO_PREFS, {}, "b");
    expect(m.groups[0].rows.map((r) => r.id)).toEqual(["a", "b"]);
    expect(m.groups[0].rows[0]).toMatchObject({ asks: true, finished: false, tier: "needs" });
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
    expect(m.flat.map((r) => r.id)).toEqual(["b", "a", "c"]);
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

  it("an unknown current id puts everything under Everywhere", () => {
    const m = buildSwitcher(terms, live, NO_PREFS, {}, "zzz");
    expect(m.groups.map((g) => g.key)).toEqual(["everywhere"]);
    expect(m.flat.every((r) => !r.current)).toBe(true);
    expect(buildSwitcher(terms, live, NO_PREFS, {}, null).groups.map((g) => g.key)).toEqual(["everywhere"]);
  });

  it("flat order equals orderHub's live order for a shuffled fixture without marks", () => {
    const many = [
      term("e", { cwd: "/w/x", started_unix: 5 }),
      term("f", { cwd: "/w/x", started_unix: 50, blocked: true }),
      term("g", { cwd: "/w/x", started_unix: 25, state: "working" }),
      term("h", { cwd: "/w/x", started_unix: 99 }),
    ];
    const shuffled = [many[2], many[0], many[3], many[1]];
    const ref = orderHub(joinHub(shuffled, live, NO_PREFS));
    const want = ref.rows.slice(0, ref.endedStart).map((r) => r.term.id);
    const m = buildSwitcher(shuffled, live, NO_PREFS, {}, "e");
    expect(m.flat.map((r) => r.id)).toEqual(want);
    expect(m.flat[0].id).toBe("f");
  });

  it("held rows come in opening order, ended ones included, and change neither the groups nor the counts", () => {
    const plain = buildSwitcher(terms, live, NO_PREFS, {}, "a");
    expect(plain.held).toEqual([]);
    const m = buildSwitcher(terms, live, NO_PREFS, {}, "a", ["c", "d", "gone", "a"]);
    expect(m.held.map((r) => [r.id, r.current, r.run === "ended"])).toEqual([
      ["c", false, false],
      ["d", false, true],
      ["a", true, false],
    ]);
    expect(m.groups).toEqual(plain.groups);
    expect(m.flat).toEqual(plain.flat);
    expect(m.count).toBe(plain.count);
  });

  it("empty input yields no groups and zero counts", () => {
    const m = buildSwitcher([], live, NO_PREFS, {}, "a");
    expect(m).toMatchObject({ groups: [], flat: [], count: 0, needs: 0 });
  });
});
