// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.resetModules();
});

const identityCalls = (f: ReturnType<typeof vi.fn>) =>
  f.mock.calls.filter((c) => String(c[0]).includes("/api/identity")).length;

describe("useArtifactHost import-time warm", () => {
  it("fires no identity fetch, now or on any retry timer, after a module import in the test environment", async () => {
    vi.useFakeTimers();
    const f = vi.fn(() => Promise.reject(new Error("down")));
    vi.stubGlobal("fetch", f);
    vi.resetModules();
    await import("./useArtifactHost");
    await vi.advanceTimersByTimeAsync(40_000); // past every 1/2/4/8/16 s retry
    expect(identityCalls(f)).toBe(0);
  });

  it("consumers still load the identity themselves on mount (the warm is not load-bearing)", async () => {
    const f = vi.fn(() =>
      Promise.resolve(new Response(JSON.stringify({ artifact_host_suffix: ".a.test" }), { status: 200 })),
    );
    vi.stubGlobal("fetch", f);
    vi.resetModules();
    const { useIdentity } = await import("./useArtifactHost");
    const { result } = renderHook(() => useIdentity());
    await waitFor(() => expect(result.current?.artifact_host_suffix).toBe(".a.test"));
    expect(identityCalls(f)).toBe(1);
  });
});
