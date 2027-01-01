// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import type { TermRow } from "../../api/terms";
import { columnBlocks, columnOrder } from "../hub/columnOrder";
import { ordered, mkTerm } from "../hub/switchTestKit";
import { buildSwitcher } from "../switcher/switcherModel";
import { FOLLOW_MS, SETTLE_MS, followNow, holdPlaces, releasePlaces, resetPlacesForTest, useHeldPlaces } from "./heldPlaces";

const G = { group: "g1", group_name: "Corpora" };
const draw = (...terms: TermRow[]): Record<string, string | null> =>
  Object.fromEntries(holdPlaces(ordered(terms)).map((r) => [r.term.id, r.placeName]));

beforeEach(() => {
  vi.useFakeTimers({ now: 1_000_000 });
  resetPlacesForTest();
});
afterEach(() => vi.useRealTimers());

describe("a row that an agent moves while it is looked at", () => {
  it("stays under its heading, says its group, and goes there when the list is opened anew", () => {
    draw(mkTerm("a"));
    const [row] = holdPlaces(ordered([mkTerm("a", G)]));
    expect(row).toMatchObject({ placeId: null, group: "g1", groupName: "Corpora" });
    releasePlaces();
    expect(draw(mkTerm("a", G))).toEqual({ a: "Corpora" });
  });

  it("goes there when this tab is shown again", () => {
    const { result } = renderHook(() => useHeldPlaces());
    draw(mkTerm("a"));
    const before = result.current;
    expect(draw(mkTerm("a", G))).toEqual({ a: null });
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    expect(result.current).not.toBe(before);
    expect(draw(mkTerm("a", G))).toEqual({ a: "Corpora" });
  });

  it("a terminal that is new to the list is never held", () => {
    draw(mkTerm("a"));
    expect(draw(mkTerm("a"), mkTerm("b", G))).toEqual({ a: null, b: "Corpora" });
  });

  it("what the first read after the opening brings is the opening", () => {
    draw(mkTerm("a"));
    releasePlaces();
    draw(mkTerm("a"));
    vi.advanceTimersByTime(SETTLE_MS - 1);
    expect(draw(mkTerm("a", G))).toEqual({ a: "Corpora" });
    vi.advanceTimersByTime(1);
    expect(draw(mkTerm("a"))).toEqual({ a: "Corpora" });
  });
});

describe("an opening while nothing is held back", () => {
  it("draws no list again, and a row that moves later is still held", () => {
    const { result } = renderHook(() => useHeldPlaces());
    draw(mkTerm("a"), mkTerm("b"));
    const before = result.current;
    act(() => releasePlaces());
    expect(result.current).toBe(before);

    // Nobody asked for the places since: where `a` stood is known all the same.
    vi.advanceTimersByTime(SETTLE_MS);
    expect(draw(mkTerm("a", G), mkTerm("b"))).toEqual({ a: null, b: null });
    act(() => releasePlaces());
    expect(result.current).not.toBe(before);
    expect(draw(mkTerm("a", G), mkTerm("b"))).toEqual({ a: "Corpora", b: null });
  });

  it("forgets a terminal that is not in the list any more", () => {
    draw(mkTerm("a"), mkTerm("b"));
    draw(mkTerm("b"));
    releasePlaces();
    vi.advanceTimersByTime(SETTLE_MS);
    expect(draw(mkTerm("a", G), mkTerm("b"))).toEqual({ a: "Corpora", b: null });
  });
});

it("the heading of a row that left keeps its place in the operator's order, with nothing else under it", () => {
  const at = (id: string, project: string, place: number, o: Partial<typeof G> = {}): TermRow => mkTerm(id, { cwd: `/w/${project}`, order_fixed: false, order_block: place, ...o });
  const keys = (...terms: TermRow[]): string[] => columnBlocks(holdPlaces(ordered(terms))).map((b) => b.key);
  const others = [at("b", "beta", 1), at("g", "gamma", 2, G)];
  const want = ["project:alpha", "project:beta", "group:g1"];
  expect(keys(at("a", "alpha", 0), ...others)).toEqual(want);
  // An agent puts it in the group: the list says the place of the group of it now.
  expect(keys(at("a", "alpha", 2, G), ...others)).toEqual(want);
  releasePlaces();
  expect(keys(at("a", "alpha", 2, G), ...others)).toEqual(want.slice(1));
});

it("a move made here shows at once, and only that one", () => {
  draw(mkTerm("a"), mkTerm("b"));
  followNow({ terms: ["a"] });
  expect(draw(mkTerm("a", G), mkTerm("b", G))).toEqual({ a: "Corpora", b: null });
  vi.advanceTimersByTime(FOLLOW_MS);
  expect(draw(mkTerm("a"), mkTerm("b", G))).toEqual({ a: "Corpora", b: null });
});

it("nothing held is the same list, so nobody renders for it", () => {
  const rows = ordered([mkTerm("a"), mkTerm("b", G)]);
  expect(holdPlaces(rows)).toBe(rows);
  expect(holdPlaces(rows)).toBe(rows);
});

it("while a row is held, the header's list and the keys of the column still walk one order", () => {
  const first = [mkTerm("a", { cwd: "/w/p1", started_unix: 3 }), mkTerm("b", { cwd: "/w/p1", started_unix: 2 }), mkTerm("c", { cwd: "/w/p2", started_unix: 1, ...G })];
  holdPlaces(ordered(first));
  const moved = [{ ...first[0], ...G }, first[1], first[2]];
  const keys = columnOrder(holdPlaces(ordered(moved))).map((r) => r.term.id);
  const header = buildSwitcher(moved, [], { labels: {}, pins: new Set() }, {}, "a", [], holdPlaces);
  expect(keys).toEqual(["c", "b", "a"]);
  expect(header.flat.map((r) => r.id)).toEqual(keys);
  expect(header.groups.map((g) => g.label)).toEqual(["Corpora", "p1"]);
  expect(header.sheet.groups[0].label).toBe("This project");
  releasePlaces();
  const after = buildSwitcher(moved, [], { labels: {}, pins: new Set() }, {}, "a", [], holdPlaces);
  expect(after.flat.map((r) => r.id)).toEqual(["c", "a", "b"]);
  expect(after.sheet.groups[0].label).toBe("This group");
});
