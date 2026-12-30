// @vitest-environment jsdom
// DISPSTALE - the board re-reads after the operator's own POST settles, so a
// tap never depends on a live SSE frame to leave Needs-you.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { queryClient } from "../api/queryClient";
import { DispatchApiError } from "../api/dispatch";
import type { LiveStatusRow } from "../api/sessions";
import { __resetAnswered } from "../lib/answeredHere";
import { LIVE_SESSIONS_KEY } from "../lib/liveSessionsKey";
import { useDispatchActions } from "./useDispatchActions";

afterEach(() => {
  cleanup();
  __resetAnswered();
  queryClient.clear();
  vi.restoreAllMocks();
});

function keys(spy: { mock: { calls: unknown[][] } }): string[] {
  return spy.mock.calls.map((c) => JSON.stringify((c[0] as { queryKey: unknown }).queryKey));
}

describe("useDispatchActions invalidation", () => {
  it("invalidates the dispatch board and the session cards after a resolved run", async () => {
    const spy = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue(undefined);
    const { result } = renderHook(() => useDispatchActions());
    await act(async () => {
      await result.current.run("approve:d-1", async () => ({ ok: true }));
    });
    expect(keys(spy)).toEqual(['["dispatch"]', '["sessions","card"]']);
    expect(result.current.error("approve:d-1")).toBeNull();
    expect(result.current.anyBusy).toBe(false);
  });

  it("invalidates too after a refused 409 and still records the refusal", async () => {
    const spy = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue(undefined);
    const { result } = renderHook(() => useDispatchActions());
    await act(async () => {
      await result.current.run("approve:d-1", async () => {
        throw new DispatchApiError(409, "not-pending", "not pending");
      });
    });
    expect(keys(spy)).toEqual(['["dispatch"]', '["sessions","card"]']);
    expect(result.current.error("approve:d-1")).toBe("not pending");
  });
});

describe("the question an accepted action answered", () => {
  const live = (over: Partial<LiveStatusRow> = {}): LiveStatusRow =>
    ({ session_id: "s1", harness: "claude", state: "working", blocked: true, blocked_since_unix: 5, request: { kind: "permission", tool: "Bash", summary: "x" }, ...over }) as LiveStatusRow;
  const seed = (row: LiveStatusRow, tool = "Bash"): void => {
    queryClient.setQueryData(LIVE_SESSIONS_KEY, [row]);
    queryClient.setQueryData(["dispatch", "pending"], { kind: "ok", data: { items: [{ id: "d-1", to: { session_id: "s1" }, answers: { tool, args_sha: "x", args_scrubbed: "x" } }], next_cursor: null } });
  };
  const asks = (): boolean | undefined => queryClient.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.[0].blocked;
  const run = async (key: string, fn: () => Promise<unknown> = async () => ({})): Promise<void> => {
    const { result } = renderHook(() => useDispatchActions());
    await act(async () => void (await result.current.run(key, fn)));
  };

  it.each(["perm:d-1", "keys:s1"])("%s takes it off the live rows at once", async (key) => {
    seed(live());
    await run(key);
    expect(asks()).toBe(false);
  });

  it("omp's plan review is a plan there", async () => {
    seed(live({ harness: "omp", request: { kind: "plan", question: "Go?" } } as Partial<LiveStatusRow>), "plan_review");
    await run("perm:d-1");
    expect(asks()).toBe(false);
  });

  it.each([
    ["approve:d-1", "Bash"],
    ["perm:d-9", "Bash"],
    ["perm:d-1", "Write"],
    ["keys:s2", "Bash"],
  ])("%s with a request for %s leaves what else is asked", async (key, tool) => {
    seed(live(), tool);
    await run(key);
    expect(asks()).toBe(true);
  });

  it("a refused one leaves it, and so does one that came after another question", async () => {
    seed(live());
    await run("perm:d-1", async () => {
      throw new DispatchApiError(409, "not-pending", "not pending");
    });
    expect(asks()).toBe(true);
    await run("perm:d-1", async () => {
      queryClient.setQueryData(LIVE_SESSIONS_KEY, [live({ blocked_since_unix: 6 })]);
    });
    expect(asks()).toBe(true);
  });
});
