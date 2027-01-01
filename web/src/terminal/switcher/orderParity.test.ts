// One order: the desktop list of terminals with its numbers (`buildSwitcher`, `holdOrder`), the Alt chords and the
// brackets walk what the column draws (`columnOrder`), whatever terminal is open and whatever this tab holds. This
// table is the single place that says so.
import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import { joinHub, orderHub } from "../hub/termHub";
import { columnBlocks, columnOrder } from "../hub/columnOrder";
import { stepTerm } from "../hub/switchModel";
import { scopeRows } from "../hub/scope";
import type { Scope } from "../hub/scopeHere";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { holdOrder } from "./jumpRows";
import { nextId } from "./switcherKeys";
import { buildSwitcher } from "./switcherModel";

const PREFS = { labels: {}, pins: new Set<string>() };

interface Case {
  name: string;
  terms: TermRow[];
  live?: ReturnType<typeof mkLive>[];
  pins?: string[];
  /** What the window is about. */
  scope?: Scope;
}

const TWO_PROJECTS: TermRow[] = [
  mkTerm("a", { cwd: "/w/p1", started_unix: 1, group: "g1", group_name: "Fonts" }),
  mkTerm("b", { cwd: "/w/p1", started_unix: 2, blocked: true }),
  mkTerm("c", { cwd: "/w/p2", started_unix: 3, group: "g1", group_name: "Fonts" }),
  mkTerm("d", { cwd: "/w/p2", started_unix: 4 }),
  mkTerm("e", { cwd: "/w/p1", started_unix: 5 }),
];

const CASES: Case[] = [
  { name: "a window of one project", terms: TWO_PROJECTS, scope: { project: "p1" } },
  { name: "a window of one group", terms: TWO_PROJECTS, scope: { group: "g1" } },
  {
    name: "needs-you terminal mid-list in a project",
    terms: [
      mkTerm("a", { cwd: "/w/p1", state: "working", started_unix: 100 }),
      mkTerm("b", { cwd: "/w/p1", state: "working", started_unix: 200 }),
      mkTerm("c", { cwd: "/w/p1", blocked: true, started_unix: 300 }),
      mkTerm("d", { cwd: "/w/p2", state: "working", started_unix: 400 }),
    ],
  },
  {
    name: "two projects, one that asks in each",
    terms: [
      mkTerm("a", { cwd: "/w/p1", started_unix: 100 }),
      mkTerm("b", { cwd: "/w/p2", started_unix: 200 }),
      mkTerm("c", { cwd: "/w/p2", blocked: true, started_unix: 150 }),
      mkTerm("d", { cwd: "/w/p1", blocked: true, started_unix: 50 }),
    ],
  },
  {
    name: "ended rows never appear",
    terms: [
      mkTerm("a", { cwd: "/w/p1", pane_dead: true }),
      mkTerm("b", { cwd: "/w/p1", started_unix: 10 }),
      mkTerm("c", { cwd: "/w/p2", pane_dead: true }),
      mkTerm("d", { cwd: "/w/p2", started_unix: 20 }),
    ],
  },
  {
    name: "a terminal whose holder does not answer never appears, whatever it was doing",
    terms: [
      mkTerm("a", { cwd: "/w/p1", stale: true, state: "working", started_unix: 40 }),
      mkTerm("b", { cwd: "/w/p1", started_unix: 10 }),
      mkTerm("c", { cwd: "/w/p2", stale: true, blocked: true, started_unix: 5 }),
      mkTerm("d", { cwd: "/w/p2", started_unix: 20 }),
      mkTerm("e", { cwd: "/w/p1", stale: true, started_unix: 30 }),
    ],
    pins: ["e"],
  },
  {
    name: "a live-status block (not the term row) puts a terminal in needs",
    terms: [mkTerm("a", { cwd: "/w/p1" }), mkTerm("b", { cwd: "/w/p1" }), mkTerm("c", { cwd: "/w/p1" })],
    live: [mkLive("s-b", { blocked: true, state: "waiting" })],
  },
  {
    name: "pinned terminals",
    terms: [mkTerm("a", { cwd: "/w/p1", started_unix: 1 }), mkTerm("b", { cwd: "/w/p1", started_unix: 2 }), mkTerm("c", { cwd: "/w/p2", started_unix: 3 })],
    pins: ["b", "c"],
  },
  {
    name: "a named group across two projects",
    terms: [
      mkTerm("a", { cwd: "/w/p1", started_unix: 1, group: "g1", group_name: "p2" }),
      mkTerm("b", { cwd: "/w/p1", started_unix: 2, state: "working" }),
      mkTerm("c", { cwd: "/w/p2", started_unix: 3, group: "g1", group_name: "p2", blocked: true }),
      mkTerm("d", { cwd: "/w/p2", started_unix: 4 }),
    ],
  },
  {
    name: "a group an agent made with one terminal in it: still under its project",
    terms: [
      mkTerm("a", { cwd: "/w/p1", started_unix: 1, group: "g1", group_name: "Fonts", group_alone: true }),
      mkTerm("b", { cwd: "/w/p1", started_unix: 2 }),
      mkTerm("c", { cwd: "/w/p2", started_unix: 3 }),
    ],
  },
  {
    name: "one project in an order of the operator's own, the other as it orders itself",
    terms: [
      mkTerm("a", { cwd: "/w/p1", started_unix: 1, order_id: 1, order_at: 2, order_fixed: true, blocked: true }),
      mkTerm("b", { cwd: "/w/p1", started_unix: 2, order_id: 2, order_at: 0, order_fixed: true }),
      mkTerm("n", { cwd: "/w/p1", started_unix: 9, order_id: 5, order_fixed: true, state: "working" }),
      mkTerm("c", { cwd: "/w/p2", started_unix: 3, order_id: 3, order_fixed: false }),
      mkTerm("d", { cwd: "/w/p2", started_unix: 8, order_id: 4, order_since_unix: 2, order_fixed: false }),
    ],
  },
];

describe("the list, its numbers and the keys are in the column's order", () => {
  for (const c of CASES) {
    it(c.name, () => {
      const prefs = { ...PREFS, pins: new Set(c.pins ?? []) };
      const live = c.live ?? [];
      const scoped = (all: ReturnType<typeof joinHub>) => scopeRows(all, c.scope ?? null);
      const every = orderHub(joinHub(c.terms, live, prefs)).rows;
      const rows = scoped(every);
      const order = columnOrder(rows).map((r) => r.term.id);
      expect([...order].sort()).toEqual(rows.filter((r) => r.run !== "ended").map((r) => r.term.id).sort());
      const all = c.terms.map((t) => t.id);
      for (const cur of [null, "zzz", ...all]) {
        const model = buildSwitcher(c.terms, live, prefs, {}, cur, all, undefined, scoped);
        // The others are elsewhere, and the phone's sheet has all of them.
        const others = every.filter((r) => r.run !== "ended" && !order.includes(r.term.id)).map((r) => r.term.id);
        expect(model.elsewhere.map((r) => r.id).sort()).toEqual(others.sort());
        expect(model.sheet.groups.flatMap((g) => g.rows)).toHaveLength(order.length + others.length);
        expect(model.flat.map((r) => r.id), `open: ${cur}`).toEqual(order);
        expect(model.groups.map((g) => [g.label, g.rows.map((r) => r.id)])).toEqual(columnBlocks(rows).map((b) => [b.name, b.rows.map((r) => r.term.id)]));
        expect([...(holdOrder(null, model.groups)?.numbers ?? [])]).toEqual(order.map((id, i) => [id, i + 1]));
        for (const dir of [1, -1] as const) expect(stepTerm(rows, cur, dir, "live"), `open: ${cur}`).toBe(nextId(model.flat, cur, dir));
      }
    });
  }
});
