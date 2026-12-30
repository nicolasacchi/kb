// @vitest-environment jsdom
// What the board keeps when a read fails: acts that arrived stay, a first read that fails says so.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";

const api = vi.hoisted(() => ({ list: vi.fn(), policy: vi.fn() }));
vi.mock("../api/dispatch", () => ({
  fetchDispatchList: api.list,
  fetchDispatchPolicy: api.policy,
  fetchDispatchRules: vi.fn(),
}));

import { useDispatch, useDispatchHolds } from "./useDispatch";

const page = { kind: "ok", data: { items: [{ seq: 1, id: "d-1", state: "pending-operator" }], next_cursor: null } };

function mount() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={qc}>{children}</QueryClientProvider>
  );
  return { qc, ...renderHook(() => useDispatch(), { wrapper }) };
}

afterEach(cleanup);

describe("useDispatch when a read fails", () => {
  it("keeps the acts it has, says the board may be old, and recovers on retry", async () => {
    api.policy.mockResolvedValue({ kind: "off" });
    api.list.mockResolvedValue(page);
    const { result, qc } = mount();
    await waitFor(() => expect(result.current.status).toBe("ready"));
    expect(result.current.refreshError).toBeNull();

    api.list.mockRejectedValue(new Error("down"));
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["dispatch"] });
    });
    await waitFor(() => expect(result.current.refreshError).toContain("down"));
    expect(result.current.status).toBe("ready");
    expect(result.current.acts.map((a) => a.id)).toEqual(["d-1"]);

    api.list.mockResolvedValue(page);
    act(() => result.current.retry());
    await waitFor(() => expect(result.current.refreshError).toBeNull());
  });

  it("a first read that fails is an error, and retry reads again", async () => {
    api.policy.mockResolvedValue({ kind: "off" });
    api.list.mockRejectedValue(new Error("down"));
    const { result } = mount();
    await waitFor(() => expect(result.current.status).toBe("error"));
    expect(result.current.error).toContain("down");

    api.list.mockResolvedValue(page);
    act(() => result.current.retry());
    await waitFor(() => expect(result.current.status).toBe("ready"));
  });
});

describe("useDispatchHolds", () => {
  it("lets go of a session whose decision no hook came for, without another event", async () => {
    const decided = {
      seq: 1,
      id: "d-1",
      kind: "answer",
      state: "queued",
      // The ten seconds end about a second from now.
      state_at: Date.now() / 1000 - 9,
      parent: null,
      actor: { id: "s-a" },
      to: { session_id: "s-a" },
      answers: { tool: "Bash", args_sha: "x", args_scrubbed: "cargo test" },
    };
    api.list.mockResolvedValue({ kind: "ok", data: { items: [decided], next_cursor: null } });
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
    const { result } = renderHook(() => useDispatchHolds("s-a"), { wrapper });
    await waitFor(() => expect(result.current).toBe(true));
    const reads = api.list.mock.calls.length;
    await waitFor(() => expect(result.current).toBe(false), { timeout: 4_000 });
    expect(api.list.mock.calls.length).toBe(reads);
  });
});
