// @vitest-environment jsdom
//
// TERMUI — the header's one read of a terminal's automatic name: through the
// real switcher pipeline with mocked data hooks.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";

const m = vi.hoisted(() => ({
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
  live: { rows: [] as unknown[], loading: false },
}));
vi.mock("./useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => m.live }));

import { useTermTitle } from "./useTermTitle";
import { mkLive, mkTerm } from "./hub/switchTestKit";
import { rememberOscTitle, setLabel } from "./hub/termPrefs";

beforeEach(() => {
  window.localStorage.clear();
  m.terms = {
    terms: [mkTerm("a", { cwd: "/w/alpha" }), mkTerm("b", { cwd: "/w/beta", state: "working" })],
    isLoading: false,
    isError: false,
  };
  m.live = { rows: [mkLive("s-a", { title: "Fix the login form" })], loading: false };
});
afterEach(cleanup);

describe("useTermTitle", () => {
  it("returns the row's automatic name, its source and its run state", () => {
    const { result } = renderHook(() => useTermTitle("a"));
    expect(result.current).toEqual({ title: "Fix the login form", source: "derived", run: "idle" });
  });

  it("a terminal with no real name yet reports the fallback source", () => {
    const { result } = renderHook(() => useTermTitle("b"));
    expect(result.current).toEqual({ title: "beta, claude, 00:16", source: "fallback", run: "working" });
  });

  it("a program that ended is ended; a row whose holder does not answer says nothing", () => {
    m.terms = {
      ...m.terms,
      terms: [mkTerm("a", { cwd: "/w/alpha", pane_dead: true }), mkTerm("b", { cwd: "/w/beta", stale: true })],
    };
    expect(renderHook(() => useTermTitle("a")).result.current?.run).toBe("ended");
    expect(renderHook(() => useTermTitle("b")).result.current?.run).toBeNull();
  });

  it("is null for an unknown or empty id", () => {
    expect(renderHook(() => useTermTitle("zzz")).result.current).toBeNull();
    expect(renderHook(() => useTermTitle("")).result.current).toBeNull();
  });

  it("follows the program title as soon as it is remembered, and a manual label after that", () => {
    const { result } = renderHook(() => useTermTitle("b"));
    act(() => rememberOscTitle("b", "\u2733 Refactor the parser"));
    expect(result.current).toMatchObject({ title: "Refactor the parser", source: "osc" });
    act(() => setLabel("b", "parser box"));
    expect(result.current).toMatchObject({ title: "parser box", source: "label" });
  });

  it("keeps its identity while another terminal changes", () => {
    const { result, rerender } = renderHook(() => useTermTitle("a"));
    const before = result.current;
    m.terms = { ...m.terms, terms: [mkTerm("a", { cwd: "/w/alpha" }), mkTerm("b", { cwd: "/w/beta", blocked: true })] };
    rerender();
    expect(result.current).toBe(before);
  });
});
