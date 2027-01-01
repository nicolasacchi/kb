// @vitest-environment jsdom
// WAYS-BUTTON - what this browser remembers of its own presses, also after a reload.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { forgetPress, pressOfTerm, pressText, rememberPress, resetPressedForTest, subscribePressed } from "./pressed";
import type { Pressed } from "./waysModel";

const now = (): number => Math.floor(Date.now() / 1000);
const press = (request: string, at = now()): Pressed => ({ request, act: "back", from: "s-first", turnId: "t-7", at });

beforeEach(() => {
  window.localStorage.clear();
  resetPressedForTest();
});
afterEach(() => vi.restoreAllMocks());

it("which message it was outlives a reload; its text does not", () => {
  const first = press("r-1");
  rememberPress("t1", first, "the words");
  expect(pressText("r-1")).toBe("the words");
  resetPressedForTest();
  expect(pressOfTerm("t1")).toEqual(first);
  expect(pressText("r-1")).toBeUndefined();
});

it("a newer press takes its place, and the end of the old one does not end it", () => {
  const told = vi.fn();
  const end = subscribePressed(told);
  rememberPress("t1", press("r-1"));
  rememberPress("t1", press("r-2"));
  forgetPress("t1", "r-1");
  expect(pressOfTerm("t1")?.request).toBe("r-2");
  forgetPress("t1", "r-2");
  expect(pressOfTerm("t1")).toBeNull();
  expect(told).toHaveBeenCalledTimes(3);
  end();
});

it("is over after a day, and a broken store is an empty one", () => {
  rememberPress("t1", press("r-1", now() - 90_000));
  resetPressedForTest();
  expect(pressOfTerm("t1")).toBeNull();
  window.localStorage.setItem("kb:term.ways-pressed", '{"t1":{"request":1}');
  resetPressedForTest();
  expect(pressOfTerm("t1")).toBeNull();
});

it("keeps the newest twenty", () => {
  for (let i = 0; i < 25; i += 1) rememberPress(`t${i}`, press(`r-${i}`, now() - 100 + i));
  expect(pressOfTerm("t4")).toBeNull();
  expect(pressOfTerm("t5")?.request).toBe("r-5");
});
