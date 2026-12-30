// POLISH - one ordering rule. The header switcher (`buildSwitcher`) and the hub's walk
// (`flattenSwitcher` over `orderHub(joinHub(...))`) must produce the same id sequence for the same
// inputs; this table is the single place that says so.
import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import { joinHub, orderHub } from "../hub/termHub";
import { flattenSwitcher, groupSwitcher } from "../hub/switchModel";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { buildSwitcher } from "./switcherModel";

const PREFS = { labels: {}, pins: new Set<string>() };

interface Case {
  name: string;
  terms: TermRow[];
  live?: ReturnType<typeof mkLive>[];
  cur: string | null;
  pins?: string[];
}

const CASES: Case[] = [
  {
    name: "needs-you terminal mid-list in the current project",
    terms: [
      mkTerm("a", { cwd: "/w/p1", state: "working", started_unix: 100 }),
      mkTerm("b", { cwd: "/w/p1", state: "working", started_unix: 200 }),
      mkTerm("c", { cwd: "/w/p1", blocked: true, started_unix: 300 }),
      mkTerm("d", { cwd: "/w/p2", state: "working", started_unix: 400 }),
    ],
    cur: "b",
  },
  {
    name: "two projects, current in the second",
    terms: [
      mkTerm("a", { cwd: "/w/p1", started_unix: 100 }),
      mkTerm("b", { cwd: "/w/p2", started_unix: 200 }),
      mkTerm("c", { cwd: "/w/p2", blocked: true, started_unix: 150 }),
      mkTerm("d", { cwd: "/w/p1", blocked: true, started_unix: 50 }),
    ],
    cur: "b",
  },
  {
    name: "ended rows never appear",
    terms: [
      mkTerm("a", { cwd: "/w/p1", pane_dead: true }),
      mkTerm("b", { cwd: "/w/p1", started_unix: 10 }),
      mkTerm("c", { cwd: "/w/p2", pane_dead: true }),
      mkTerm("d", { cwd: "/w/p2", started_unix: 20 }),
    ],
    cur: "b",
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
    cur: "b",
    pins: ["e"],
  },
  {
    name: "null current: no project group",
    terms: [mkTerm("a", { cwd: "/w/p1" }), mkTerm("b", { cwd: "/w/p2", blocked: true }), mkTerm("c", { cwd: "/w/p1" })],
    cur: null,
  },
  {
    name: "unknown current id behaves like null",
    terms: [mkTerm("a", { cwd: "/w/p1" }), mkTerm("b", { cwd: "/w/p2", blocked: true })],
    cur: "zzz",
  },
  {
    name: "a live-status block (not the term row) puts a terminal in needs",
    terms: [mkTerm("a", { cwd: "/w/p1" }), mkTerm("b", { cwd: "/w/p1" }), mkTerm("c", { cwd: "/w/p1" })],
    live: [mkLive("s-b", { blocked: true, state: "waiting" })],
    cur: "a",
  },
  {
    name: "pinned terminals",
    terms: [mkTerm("a", { cwd: "/w/p1", started_unix: 1 }), mkTerm("b", { cwd: "/w/p1", started_unix: 2 }), mkTerm("c", { cwd: "/w/p2", started_unix: 3 })],
    cur: "a",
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
    cur: "a",
  },
  {
    name: "a group an agent made with one terminal in it: still under its project",
    terms: [
      mkTerm("a", { cwd: "/w/p1", started_unix: 1, group: "g1", group_name: "Fonts", group_alone: true }),
      mkTerm("b", { cwd: "/w/p1", started_unix: 2 }),
      mkTerm("c", { cwd: "/w/p2", started_unix: 3 }),
    ],
    cur: "a",
  },
];

describe("switcher order parity (header switcher == hub model)", () => {
  for (const c of CASES) {
    it(c.name, () => {
      const prefs = { ...PREFS, pins: new Set(c.pins ?? []) };
      const live = c.live ?? [];
      const hubRows = orderHub(joinHub(c.terms, live, prefs)).rows;
      const expected = flattenSwitcher(hubRows, c.cur).map((r) => r.term.id);
      const model = buildSwitcher(c.terms, live, prefs, {}, c.cur);
      expect(model.flat.map((r) => r.id)).toEqual(expected);
      expect(model.groups.flatMap((g) => g.rows.map((r) => r.id))).toEqual(expected);
      // Group membership comes from the hub's grouping, not a second derivation.
      const cur = hubRows.find((r) => r.term.id === c.cur);
      const g = groupSwitcher(hubRows, cur?.project ?? null, [], cur?.placeId ?? null);
      expect(model.groups.find((x) => x.key !== "everywhere")?.rows.map((r) => r.id) ?? []).toEqual(g.thisProject.map((r) => r.term.id));
      expect(model.groups.find((x) => x.key === "everywhere")?.rows.map((r) => r.id) ?? []).toEqual(g.everywhere.map((r) => r.term.id));
      expect(model.flat.some((r) => g.ended.some((e) => e.term.id === r.id))).toBe(false);
    });
  }
});
