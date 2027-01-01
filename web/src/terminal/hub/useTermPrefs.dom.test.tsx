// @vitest-environment jsdom
//
// The one snapshot of this browser's labels, pins and names that every reader of the page shares.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { LABELS_KEY, __resetOscMemo, loadPrefs, rememberFacts, rememberNames, setLabel } from "./termPrefs";
import { useTermPrefs } from "./useTermPrefs";

beforeEach(() => {
  window.localStorage.clear();
  __resetOscMemo();
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const labelReads = (spy: { mock: { calls: unknown[][] } }): number => spy.mock.calls.filter(([key]) => key === LABELS_KEY).length;

it("every reader has the same object, and the storage is read once for all of them", () => {
  setLabel("a", "build box");
  const read = vi.spyOn(Storage.prototype, "getItem");
  const readers = [1, 2, 3].map(() => renderHook(() => useTermPrefs()));
  expect(readers[0].result.current.labels).toEqual({ a: "build box" });
  for (const r of readers) expect(r.result.current).toBe(readers[0].result.current);
  expect(labelReads(read)).toBe(1);

  act(() => setLabel("a", "release box"));
  for (const r of readers) expect(r.result.current).toBe(readers[0].result.current);
  expect(readers[2].result.current.labels).toEqual({ a: "release box" });
});

it("what is stored beside a name draws nobody again", () => {
  let draws = 0;
  const { result } = renderHook(() => {
    draws += 1;
    return useTermPrefs();
  });
  act(() => rememberNames([{ id: "a", title: "Fix it", source: "derived", sid: "s-a" }]));
  const before = result.current;
  expect(before.names?.a?.name).toBe("Fix it");
  const then = draws;
  // Every write has a later time, and the store keeps it.
  vi.spyOn(Date, "now").mockReturnValue(Date.now() + 5000);
  act(() => rememberFacts([{ id: "a", cwd: "/w/p1", harness: "claude", started: 7, sid: "s-a" }]));
  expect(loadPrefs().names.a.facts?.cwd).toBe("/w/p1");
  expect(result.current).toBe(before);
  expect(draws).toBe(then);
});

it("a reader that comes after the last one has gone reads the storage as it is then", () => {
  setLabel("a", "first");
  const one = renderHook(() => useTermPrefs());
  expect(one.result.current.labels).toEqual({ a: "first" });
  one.unmount();
  // No event says so: nobody was there to hear it.
  window.localStorage.setItem(LABELS_KEY, JSON.stringify([["a", "second"]]));
  expect(renderHook(() => useTermPrefs()).result.current.labels).toEqual({ a: "second" });
});
