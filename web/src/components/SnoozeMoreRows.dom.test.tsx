// @vitest-environment jsdom
// SNOOZE - the phone session page offers snooze through the More sheet rows.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";

const live = vi.hoisted(() => ({ rows: [] as unknown[] }));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: live.rows, loading: false }) }));

import { useSnoozeMoreRows } from "./SnoozeControl";
import { __resetSnoozes, peekSnoozes } from "../lib/snoozeStore";

type Row = { label: string; caption?: string; testId?: string; onSelect: () => void };
const rowsOf = (r: unknown): Row[] => r as Row[];

const waiting = { session_id: "s1", state: "waiting", blocked: false, holder: "human" };

beforeEach(() => {
  localStorage.clear();
  __resetSnoozes();
});
afterEach(() => {
  __resetSnoozes();
});

describe("useSnoozeMoreRows", () => {
  it("offers four snooze rows for a waiting session, then a single Unsnooze row once snoozed", () => {
    live.rows = [waiting];
    const { result } = renderHook(() => useSnoozeMoreRows("s1"));
    const cur = () => rowsOf(result.current);
    expect(cur().map((r) => r.testId)).toEqual([
      "session-snooze-15m",
      "session-snooze-1h",
      "session-snooze-tomorrow",
      "session-snooze-change",
    ]);
    expect(cur()[3].label).toBe("Snooze until it changes");
    act(() => cur()[0].onSelect());
    expect(peekSnoozes().map((e) => e.sid)).toEqual(["s1"]);
    expect(cur()).toHaveLength(1);
    expect(cur()[0].label).toBe("Unsnooze");
    expect(cur()[0].caption).toMatch(/^snoozed until (tomorrow )?\d{2}:\d{2}$/);
    act(() => cur()[0].onSelect());
    expect(peekSnoozes()).toEqual([]);
    expect(cur()).toHaveLength(4);
  });

  it("offers nothing for a working session or a session with no live row", () => {
    live.rows = [{ ...waiting, state: "working", holder: "agent" }];
    expect(renderHook(() => useSnoozeMoreRows("s1")).result.current).toEqual([]);
    live.rows = [];
    expect(renderHook(() => useSnoozeMoreRows("s1")).result.current).toEqual([]);
  });
});
