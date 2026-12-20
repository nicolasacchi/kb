// BOARDCOLS - the Columns grouping, the state-age text, the href builder's `view`/`act` and the stored layout.
import { describe, expect, it } from "vitest";
import {
  BOARD_VIEW_KEY,
  COLUMNS,
  boardHref,
  buildBoardFilter,
  columnOf,
  effectiveView,
  getBoardView,
  parseBoardFilter,
  setBoardView,
  stateAgeText,
} from "./dispatchBoard";

describe("columnOf", () => {
  // The whole state vocabulary (DispatchAct.state) plus the open-ended refused:<why> and the server's `unknown`.
  const TABLE: Record<string, string> = {
    "pending-operator": "waiting",
    queued: "queued",
    delivered: "delivered",
    seen: "delivered",
    replied: "done",
    "refused:denied": "closed",
    "refused:x": "closed",
    "refused:": "closed",
    expired: "closed",
    cancelled: "closed",
    ended: "closed",
    unknown: "closed",
    "a-state-from-a-newer-daemon": "closed",
  };

  it("pins every state to exactly one column", () => {
    for (const [state, col] of Object.entries(TABLE)) expect(columnOf(state), state).toBe(col);
    const ids = COLUMNS.map((c) => c.id);
    expect(ids).toEqual(["waiting", "queued", "delivered", "done", "closed"]);
    for (const state of Object.keys(TABLE)) expect(ids.filter((id) => id === columnOf(state))).toHaveLength(1);
  });
});

describe("stateAgeText", () => {
  const T = 1_700_000_000;
  const at = (secs: number) => (T + secs) * 1000;
  it("reads from state_at, falling back to at", () => {
    expect(stateAgeText({ at: T - 7200, state_at: T - 180 }, at(0))).toBe("for 3 min");
    expect(stateAgeText({ at: T - 180 }, at(0))).toBe("for 3 min");
  });
  it("formats 0 s, 59 s, minutes, hours and days", () => {
    expect(stateAgeText({ at: T }, at(0))).toBe("just now");
    expect(stateAgeText({ at: T }, at(59))).toBe("just now");
    expect(stateAgeText({ at: T }, at(60))).toBe("for 1 min");
    expect(stateAgeText({ at: T }, at(3 * 60))).toBe("for 3 min");
    expect(stateAgeText({ at: T }, at(2 * 3600))).toBe("for 2 h");
    expect(stateAgeText({ at: T }, at(3 * 86400))).toBe("for 3 d");
  });
  it("clamps a clock that is behind the daemon's", () => {
    expect(stateAgeText({ at: T, state_at: T + 500 }, at(0))).toBe("just now");
  });
});

describe("boardHref with view and act", () => {
  it("leaves every existing href byte-identical", () => {
    expect(boardHref({})).toBe("/dispatch");
    expect(boardHref({ session: "s-1" })).toBe("/dispatch?session=s-1");
    expect(boardHref({ session: "s-1", root: "d-2", pending: true })).toBe("/dispatch?session=s-1&root=d-2&pending=1");
  });
  it("composes view and act after the filters, in a fixed order", () => {
    expect(boardHref({ view: "columns" })).toBe("/dispatch?view=columns");
    expect(boardHref({ act: "d-12" })).toBe("/dispatch?act=d-12");
    expect(boardHref({ act: "d-4", session: "s-1", view: "columns", pending: true })).toBe(
      "/dispatch?session=s-1&pending=1&view=columns&act=d-4",
    );
  });
  it("round-trips, and drops a bad act token or an unknown view", () => {
    for (const f of [{ view: "columns" as const }, { act: "d-3" }, { session: "s-1", act: "d-3", view: "columns" as const }]) {
      expect(parseBoardFilter(buildBoardFilter(f))).toEqual(f);
    }
    expect(parseBoardFilter("?act=d%203&view=list")).toEqual({});
    expect(buildBoardFilter({ act: "bad token" })).toBe("");
  });
});

describe("the stored layout", () => {
  const mem = () => {
    const m = new Map<string, string>();
    return {
      getItem: (k: string) => m.get(k) ?? null,
      setItem: (k: string, v: string) => void m.set(k, v),
      removeItem: (k: string) => void m.delete(k),
    };
  };
  it("stores Columns and forgets it on List", () => {
    const s = mem();
    expect(getBoardView(s)).toBeUndefined();
    setBoardView("columns", s);
    expect(s.getItem(BOARD_VIEW_KEY)).toBe("columns");
    expect(getBoardView(s)).toBe("columns");
    setBoardView(undefined, s);
    expect(getBoardView(s)).toBeUndefined();
  });
  it("degrades to List when storage throws", () => {
    const bad = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
      removeItem: () => {
        throw new Error("denied");
      },
    };
    expect(getBoardView(bad)).toBeUndefined();
    expect(() => setBoardView("columns", bad)).not.toThrow();
  });
  it("the URL beats the stored choice, which is used when the URL is silent", () => {
    expect(effectiveView("columns", undefined)).toBe("columns");
    expect(effectiveView(undefined, "columns")).toBe("columns");
    expect(effectiveView(undefined, undefined)).toBeUndefined();
  });
});
