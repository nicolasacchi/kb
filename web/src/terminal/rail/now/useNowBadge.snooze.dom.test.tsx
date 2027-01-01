// @vitest-environment jsdom
// SNOOZE - the Now tab's badge disappears while the bound session is snoozed and returns on wake.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";

const live = vi.hoisted(() => ({ rows: [] as unknown[] }));
vi.mock("../../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: live.rows, loading: false }) }));
vi.mock("./useNowBoard", () => ({ useNowBoard: () => ({ waits: [] }) }));

import { useNowBadge } from "./useNowBadge";
import { TermRailContext } from "../context";
import { makeSnooze } from "../../../lib/snooze";
import { __resetSnoozes, addSnooze, removeSnooze } from "../../../lib/snoozeStore";
import type { LiveStatusRow } from "../../../api/sessions";

function Badge() {
  return <span data-testid="b">{String(useNowBadge())}</span>;
}
const ui = () => (
  <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: "sid-1", presumed: false }}>
    <Badge />
  </TermRailContext.Provider>
);

beforeEach(() => {
  localStorage.clear();
  __resetSnoozes();
});
afterEach(cleanup);

describe("useNowBadge and snooze", () => {
  it("is 1 while blocked, undefined while snoozed, 1 again on wake", () => {
    const r = { session_id: "sid-1", state: "working", blocked: true, blocked_since_unix: 5 } as unknown as LiveStatusRow;
    live.rows = [r];
    render(ui());
    expect(screen.getByTestId("b").textContent).toBe("1");
    act(() => addSnooze(makeSnooze(r, "1h", Date.now())));
    expect(screen.getByTestId("b").textContent).toBe("undefined");
    act(() => removeSnooze("sid-1"));
    expect(screen.getByTestId("b").textContent).toBe("1");
  });
});
