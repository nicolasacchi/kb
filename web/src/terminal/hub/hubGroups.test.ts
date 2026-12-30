import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import { groupHub, groupSummary } from "./hubGroups";
import { joinHub, orderHub, type HubRow } from "./termHub";

function term(id: string, o: Partial<TermRow> = {}): TermRow {
  return {
    id,
    harness: "claude",
    cwd: "/w/alpha",
    started_unix: 100,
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

/** The page's own pipeline: joined, then ordered. */
const rowsOf = (terms: TermRow[]): HubRow[] => orderHub(joinHub(terms, [], { labels: {}, pins: new Set() })).rows;
const ids = (rows: HubRow[]): string[] => rows.map((r) => r.term.id);

describe("groupHub", () => {
  it("no rows, no groups", () => {
    expect(groupHub([])).toEqual([]);
  });

  it("orders projects by their most urgent state, a project with only completed terminals last", () => {
    const groups = groupHub(
      rowsOf([
        term("done", { cwd: "/w/done", pane_dead: true, started_unix: 900 }),
        term("idle", { cwd: "/w/idle", started_unix: 800 }),
        term("new", { cwd: "/w/starting", session_id: null, started_unix: 700 }),
        term("stall", { cwd: "/w/stalled", state: "stalled", started_unix: 600 }),
        term("work", { cwd: "/w/working", state: "working", started_unix: 500 }),
        term("ask", { cwd: "/w/needs", blocked: true, started_unix: 400 }),
      ]),
    );
    expect(groups.map((g) => g.project)).toEqual(["needs", "working", "stalled", "idle", "starting", "done"]);
    expect(groups.map((g) => g.run)).toEqual(["needs", "working", "stalled", "idle", "starting", "ended"]);
  });

  it("a project's state is the worst of its live rows, whatever its completed rows are", () => {
    const [g] = groupHub(
      rowsOf([
        term("a", { pane_dead: true }),
        term("b"),
        term("c", { state: "working" }),
      ]),
    );
    expect(g.run).toBe("working");
  });

  it("equal states: the project with the newest terminal first, then by name", () => {
    const groups = groupHub(
      rowsOf([
        term("z1", { cwd: "/w/zeta", started_unix: 100 }),
        term("b1", { cwd: "/w/beta", started_unix: 100 }),
        term("m1", { cwd: "/w/mid", started_unix: 50 }),
        term("m2", { cwd: "/w/mid", started_unix: 300, pane_dead: true }),
        term("a1", { cwd: "/w/alpha", started_unix: 200 }),
      ]),
    );
    // mid's newest terminal is a completed one: it still counts for recency.
    expect(groups.map((g) => g.project)).toEqual(["mid", "alpha", "beta", "zeta"]);
  });

  it("splits live from completed and keeps the input order in both", () => {
    const rows = rowsOf([
      term("old", { started_unix: 10 }),
      term("dead-old", { pane_dead: true, started_unix: 20 }),
      term("gone", { stale: true, started_unix: 30 }),
      term("new", { started_unix: 40 }),
      term("dead-new", { pane_dead: true, started_unix: 50 }),
      term("ask", { blocked: true, started_unix: 5 }),
      term("other", { cwd: "/w/beta", started_unix: 60 }),
    ]);
    const alpha = groupHub(rows).find((g) => g.project === "alpha")!;
    const order = ids(rows);
    const inInputOrder = (xs: string[]): string[] => [...xs].sort((a, b) => order.indexOf(a) - order.indexOf(b));
    expect(ids(alpha.live)).toEqual(["ask", "new", "old"]);
    expect(ids(alpha.live)).toEqual(inInputOrder(ids(alpha.live)));
    expect([...ids(alpha.ended)].sort()).toEqual(["dead-new", "dead-old", "gone"]);
    expect(ids(alpha.ended)).toEqual(inInputOrder(ids(alpha.ended)));
  });

  it("a named group and a project of the same name stay two headings, the named one first", () => {
    const g = { group: "g1", group_name: "beta" };
    const groups = groupHub(
      rowsOf([
        term("p", { cwd: "/w/beta", blocked: true }),
        term("n1", { cwd: "/w/beta", ...g }),
        term("n2", { cwd: "/w/alpha", ...g }),
      ]),
    );
    expect(groups.map((x) => [x.project, x.named, ids(x.live)])).toEqual([
      ["beta", "g1", ["n1", "n2"]],
      ["beta", null, ["p"]],
    ]);
    expect(new Set(groups.map((x) => x.key)).size).toBe(2);
  });

  it("named groups stand by name and their running rows by age: a change of state moves neither", () => {
    const zeta = { group: "g1", group_name: "zeta" };
    const eta = { group: "g2", group_name: "Eta" };
    const read = (o: Partial<TermRow>): unknown =>
      groupHub(
        rowsOf([
          term("z-new", { started_unix: 30, ...zeta, ...o }),
          term("z-old", { started_unix: 10, ...zeta }),
          term("e", { started_unix: 20, ...eta }),
          term("p", { started_unix: 40, cwd: "/w/alpha" }),
        ]),
      ).map((x) => [x.project, ids(x.live)]);
    const still = [
      ["Eta", ["e"]],
      ["zeta", ["z-old", "z-new"]],
      ["alpha", ["p"]],
    ];
    expect(read({})).toEqual(still);
    expect(read({ blocked: true })).toEqual(still);
    expect(read({ state: "working" })).toEqual(still);
  });

  it("loses no row and draws none twice, whatever its group is", () => {
    const terms = [
      term("none"),
      term("in", { group: "g1", group_name: "One" }),
      term("over", { group: "g1", group_name: "One", pane_dead: true }),
      term("alone", { group: "g2", group_name: "Two", group_alone: true }),
      term("half", { group: "g3" }),
      term("stale", { group: "g4", group_name: "Four", stale: true }),
    ];
    const seen = groupHub(rowsOf(terms)).flatMap((x) => [...ids(x.live), ...ids(x.ended)]);
    expect(seen.sort()).toEqual(terms.map((t) => t.id).sort());
  });

  it("counts every state, and a terminal whose holder is gone as completed", () => {
    const [g] = groupHub(
      rowsOf([
        term("a", { blocked: true }),
        term("b", { state: "working" }),
        term("c", { state: "working" }),
        term("d"),
        term("e", { pane_dead: true }),
        term("f", { stale: true, state: "working" }),
      ]),
    );
    expect(g.counts).toEqual({ needs: 1, working: 2, stalled: 0, idle: 1, starting: 0, ended: 2 });
    expect(g.run).toBe("needs");
  });

  it("a project with only completed terminals has no live rows and reads ended", () => {
    const [g] = groupHub(rowsOf([term("a", { pane_dead: true }), term("b", { stale: true, state: "working" })]));
    expect(g.live).toEqual([]);
    expect(g.ended).toHaveLength(2);
    expect(g.run).toBe("ended");
    expect(g.counts.ended).toBe(2);
    expect(g.counts.working).toBe(0);
  });
});

describe("groupSummary", () => {
  it("lists the non-zero counts in attention order and calls ended terminals ended", () => {
    expect(groupSummary({ needs: 0, working: 2, stalled: 0, idle: 1, starting: 0, ended: 3 })).toBe(
      "2 working \u00b7 1 idle \u00b7 3 ended",
    );
    expect(groupSummary({ needs: 1, working: 0, stalled: 1, idle: 0, starting: 1, ended: 0 })).toBe(
      "1 needs you \u00b7 1 stalled \u00b7 1 starting",
    );
    expect(groupSummary({ needs: 0, working: 0, stalled: 0, idle: 0, starting: 0, ended: 0 })).toBe("");
  });
});
