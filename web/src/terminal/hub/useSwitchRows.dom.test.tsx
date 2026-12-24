// @vitest-environment jsdom
//
// TERMUI — the switcher's row pipeline through the real hook with mocked data
// hooks: prefs are live (no remount needed) and a row keeps the name it had.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";

const m = vi.hoisted(() => ({
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
  live: { rows: [] as unknown[], loading: false },
}));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => m.live }));
// The real join and the real name store, counted.
vi.mock("./termHub", async (orig) => {
  const real = await orig<typeof import("./termHub")>();
  return { ...real, joinHub: vi.fn(real.joinHub) };
});
vi.mock("./termPrefs", async (orig) => {
  const real = await orig<typeof import("./termPrefs")>();
  return { ...real, rememberNames: vi.fn(real.rememberNames) };
});

import { useSwitchRows } from "./useSwitchRows";
import { mkLive, mkTerm } from "./switchTestKit";
import { joinHub } from "./termHub";
import {
  LABELS_KEY,
  NAMES_KEY,
  __resetOscMemo,
  loadPrefs,
  rememberNames,
  rememberOscTitle,
  setLabel,
  togglePin,
} from "./termPrefs";

beforeEach(() => {
  vi.mocked(joinHub).mockClear();
  vi.mocked(rememberNames).mockClear();
  window.localStorage.clear();
  __resetOscMemo();
  m.terms = { terms: [mkTerm("a"), mkTerm("b", { started_unix: 2000 })], isLoading: false, isError: false };
  m.live = { rows: [mkLive("s-a", { title: "Fix it" })], loading: false };
});
afterEach(() => {
  cleanup();
});

const titles = (rows: { term: { id: string }; title: string }[]): Record<string, string> =>
  Object.fromEntries(rows.map((r) => [r.term.id, r.title]));

describe("useSwitchRows", () => {
  it("shows a rename and a pin at once, without a remount", () => {
    const { result } = renderHook(() => useSwitchRows());
    expect(titles(result.current).a).toBe("Fix it");
    expect(result.current.map((r) => r.term.id)).toEqual(["b", "a"]);

    act(() => setLabel("a", "build box"));
    expect(titles(result.current).a).toBe("build box");

    act(() => void togglePin("a"));
    expect(result.current.map((r) => [r.term.id, r.tier])).toEqual([
      ["a", "pinned"],
      ["b", "idle"],
    ]);
  });

  it("follows a change made in another tab, and ignores unrelated storage keys", () => {
    const { result } = renderHook(() => useSwitchRows());
    window.localStorage.setItem(LABELS_KEY, JSON.stringify([["a", "other tab"]]));
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: "kb-something-else" })));
    expect(titles(result.current).a).toBe("Fix it");
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: LABELS_KEY })));
    expect(titles(result.current).a).toBe("other tab");

    window.localStorage.clear();
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: null })));
    expect(titles(result.current).a).toBe("Fix it");
  });

  it("names a row from the program's terminal title as soon as it is remembered", () => {
    const { result } = renderHook(() => useSwitchRows());
    act(() => rememberOscTitle("b", "\u2733 Wire the rail"));
    const b = result.current.find((r) => r.term.id === "b");
    expect([b?.title, b?.titleSource]).toEqual(["Wire the rail", "osc"]);
  });

  it("an ended, unbound row keeps the name it had", () => {
    const { result, rerender } = renderHook(() => useSwitchRows());
    expect(loadPrefs().names.a).toMatchObject({ name: "Fix it", source: "derived" });
    expect(loadPrefs().names.b).toBeUndefined(); // a fallback is not a name worth keeping

    m.terms = { terms: [mkTerm("a", { pane_dead: true, session_id: null })], isLoading: false, isError: false };
    m.live = { rows: [], loading: false };
    rerender();
    const [a] = result.current;
    expect([a?.title, a?.titleSource, a?.run]).toEqual(["Fix it", "memory", "ended"]);
  });

  it("a terminal re-bound to another session does not show the old session's name", () => {
    const { result, rerender } = renderHook(() => useSwitchRows());
    expect(loadPrefs().names.a).toMatchObject({ name: "Fix it", source: "derived", sid: "s-a" });
    const a = () => result.current.find((r) => r.term.id === "a");

    // The live row drops out while the same session is still bound: the name stays.
    m.live = { rows: [], loading: false };
    rerender();
    expect([a()?.title, a()?.titleSource]).toEqual(["Fix it", "memory"]);

    // The terminal now runs another session the daemon has no name for yet.
    m.terms = { terms: [mkTerm("a", { session_id: "s-next" })], isLoading: false, isError: false };
    rerender();
    expect([a()?.title, a()?.titleSource]).toEqual(["a, claude, 00:16", "fallback"]);

    // Its own name arrives, and replaces the remembered one.
    m.live = { rows: [mkLive("s-next", { title: "Review the diff" })], loading: false };
    rerender();
    expect([a()?.title, a()?.titleSource]).toEqual(["Review the diff", "derived"]);
    expect(loadPrefs().names.a).toMatchObject({ name: "Review the diff", sid: "s-next" });
  });

  it("another tab's name write is never answered with a write of our own; a new daemon answer is", () => {
    const { result, rerender } = renderHook(() => useSwitchRows());
    expect(loadPrefs().names.a).toMatchObject({ name: "Fix it", source: "derived" });
    vi.mocked(rememberNames).mockClear();

    // Another tab, whose live cache holds an older title, stored its own name for the same terminal.
    const theirs = JSON.stringify([["a", { name: "An older title", source: "derived", at: 5 }]]);
    window.localStorage.setItem(NAMES_KEY, theirs);
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: NAMES_KEY })));
    expect(rememberNames).not.toHaveBeenCalled();
    expect(window.localStorage.getItem(NAMES_KEY)).toBe(theirs);
    expect(titles(result.current).a).toBe("Fix it"); // this tab still names the row from its own live answer

    // A rename here is prefs-only too.
    act(() => setLabel("b", "build box"));
    expect(rememberNames).not.toHaveBeenCalled();
    expect(window.localStorage.getItem(NAMES_KEY)).toBe(theirs);

    // This tab's own news from the daemon: now it writes what it knows.
    m.live = { rows: [mkLive("s-a", { title: "Fix it" })], loading: false };
    rerender();
    expect(rememberNames).toHaveBeenCalledTimes(1);
    expect(loadPrefs().names.a).toMatchObject({ name: "Fix it", source: "derived" });
  });

  it("a fresh mount reads storage as it is now", () => {
    setLabel("a", "first");
    const one = renderHook(() => useSwitchRows());
    expect(titles(one.result.current).a).toBe("first");
    one.unmount();
    window.localStorage.clear();
    const two = renderHook(() => useSwitchRows());
    expect(titles(two.result.current).a).toBe("Fix it");
  });
});

describe("useSwitchRows shared join", () => {
  // Three callers in one tree, as the frame, the switcher and the peek host are.
  const three = () => renderHook(() => [useSwitchRows(), useSwitchRows(), useSwitchRows()]);

  beforeEach(() => {
    // No row carries an automatic name, so mounting writes no prefs of its own.
    m.live = { rows: [], loading: false };
  });

  it("every caller reads the one array, joined once", () => {
    const { result, rerender } = three();
    const [a, b, c] = result.current;
    expect(a.map((r) => r.term.id)).toEqual(["b", "a"]);
    expect(b).toBe(a);
    expect(c).toBe(a);
    expect(joinHub).toHaveBeenCalledTimes(1);

    // A re-render with nothing changed joins nothing and keeps the array.
    rerender();
    expect(result.current[0]).toBe(a);
    expect(joinHub).toHaveBeenCalledTimes(1);
  });

  it("a prefs change joins once for all callers, and each sees it", () => {
    const { result } = three();
    act(() => setLabel("a", "build box"));
    expect(joinHub).toHaveBeenCalledTimes(2);
    for (const rows of result.current) expect(titles(rows).a).toBe("build box");
    expect(result.current[2]).toBe(result.current[0]);
  });

  it("new live rows or a new term list join once for all callers", () => {
    const { result, rerender } = three();
    m.live = { rows: [mkLive("s-b", { state: "working" })], loading: false };
    rerender();
    expect(joinHub).toHaveBeenCalledTimes(2);
    expect(result.current.map((rows) => rows.find((r) => r.term.id === "b")?.run)).toEqual(["working", "working", "working"]);

    m.terms = { terms: [mkTerm("a")], isLoading: false, isError: false };
    rerender();
    expect(joinHub).toHaveBeenCalledTimes(3);
    expect(result.current.map((rows) => rows.map((r) => r.term.id))).toEqual([["a"], ["a"], ["a"]]);
  });

  it("the names are remembered once per change, not once per caller", () => {
    const { rerender } = three();
    expect(rememberNames).toHaveBeenCalledTimes(1);
    rerender();
    expect(rememberNames).toHaveBeenCalledTimes(1);
    // A change of prefs alone re-joins but is not this tab's news: nothing to remember.
    act(() => setLabel("a", "build box"));
    expect(rememberNames).toHaveBeenCalledTimes(1);
    m.live = { rows: [mkLive("s-b", { state: "working" })], loading: false };
    rerender();
    expect(rememberNames).toHaveBeenCalledTimes(2);
  });

  it("a caller mounted later joins nothing new", () => {
    const first = renderHook(() => useSwitchRows());
    const later = renderHook(() => useSwitchRows());
    expect(later.result.current).toBe(first.result.current);
    expect(joinHub).toHaveBeenCalledTimes(1);
  });
});
