// @vitest-environment jsdom
// DISPSTALE - the board re-reads after the operator's own POST settles, so a
// tap never depends on a live SSE frame to leave Needs-you.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { queryClient } from "../api/queryClient";
import { DispatchApiError } from "../api/dispatch";
import { useDispatchActions } from "./useDispatchActions";

afterEach(() => {
  cleanup();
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
