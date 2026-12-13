// @vitest-environment jsdom
//
// TOUCHFIX - the detail query re-reads a `pending` touches lane on a bounded
// schedule (max retries, fixed spacing) and never polls once it completed.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  TOUCHES_PENDING_MAX_RETRIES,
  TOUCHES_PENDING_RETRY_MS,
  touchesRetryInterval,
  useSessionDetail,
} from "./useSessions";

const h = vi.hoisted(() => ({ touches: vi.fn() }));

vi.mock("../api/sessions", async (orig) => {
  const real = await orig<typeof import("../api/sessions")>();
  return {
    ...real,
    fetchSession: async () => ({ session_id: "s1" }),
    fetchSessionMemories: async () => [],
    fetchSessionRecalls: async () => [],
    fetchSessionTouches: (...a: unknown[]) => h.touches(...a),
    fetchSessionReadings: async () => [],
    fetchSessionFiles: async () => [],
    fetchSessionDecisions: async () => [],
    fetchSessionCommits: async () => [],
    fetchSessionResearch: async () => [],
    fetchSessionComments: async () => ({ artifacts: [], total: 0, raised: [] }),
  };
});

const PENDING = { artifact_ids: [], confidence: "exact", artifacts: [], pending: true };
const DONE = { artifact_ids: ["aaaaaaaaaaaa"], confidence: "exact", artifacts: [] };

function wrapper() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={qc}>{children}</QueryClientProvider>
  );
}

async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  h.touches.mockReset();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("touchesRetryInterval", () => {
  it("is off for a completed or absent touches lane", () => {
    expect(touchesRetryInterval(null, 0)).toBe(false);
    expect(touchesRetryInterval(undefined, 0)).toBe(false);
    expect(touchesRetryInterval(DONE as never, 1)).toBe(false);
  });
  it("runs while pending, up to the cap, then stops", () => {
    expect(touchesRetryInterval(PENDING as never, 1)).toBe(TOUCHES_PENDING_RETRY_MS);
    expect(touchesRetryInterval(PENDING as never, TOUCHES_PENDING_MAX_RETRIES)).toBe(
      TOUCHES_PENDING_RETRY_MS,
    );
    expect(touchesRetryInterval(PENDING as never, TOUCHES_PENDING_MAX_RETRIES + 1)).toBe(false);
  });
});

describe("useSessionDetail touches retry", () => {
  it("re-reads a pending lane until it completes, then stops", async () => {
    h.touches
      .mockResolvedValueOnce(PENDING)
      .mockResolvedValueOnce(PENDING)
      .mockResolvedValue(DONE);
    const { result } = renderHook(() => useSessionDetail("s1"), { wrapper: wrapper() });
    await advance(0);
    expect(h.touches).toHaveBeenCalledTimes(1);
    expect(result.current.touches?.pending).toBe(true);
    await advance(TOUCHES_PENDING_RETRY_MS);
    await advance(TOUCHES_PENDING_RETRY_MS);
    await advance(50);
    expect(h.touches).toHaveBeenCalledTimes(3);
    expect(result.current.touches?.pending).toBeUndefined();
    expect(result.current.touches?.artifact_ids).toEqual(["aaaaaaaaaaaa"]);
    await advance(TOUCHES_PENDING_RETRY_MS * 4);
    expect(h.touches).toHaveBeenCalledTimes(3);
  });

  it("gives up after the cap when the lane never completes", async () => {
    h.touches.mockResolvedValue(PENDING);
    renderHook(() => useSessionDetail("s1"), { wrapper: wrapper() });
    await advance(0);
    for (let i = 0; i < TOUCHES_PENDING_MAX_RETRIES + 3; i++) {
      await advance(TOUCHES_PENDING_RETRY_MS);
    }
    expect(h.touches).toHaveBeenCalledTimes(1 + TOUCHES_PENDING_MAX_RETRIES);
    await advance(TOUCHES_PENDING_RETRY_MS * 10);
    expect(h.touches).toHaveBeenCalledTimes(1 + TOUCHES_PENDING_MAX_RETRIES);
  });
});
