// @vitest-environment jsdom
// MINORSPA (TERMLINKS) - the REAL useIdLinkDispatch (TerminalPanel's tests replace it): false with no
// QueryClient and no request, true on a 200 probe, and the same cache entry as useDispatchEnabled.

import type { ReactNode } from "react";
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DISPATCH_PROBE_KEY, DISPATCH_PROBE_OPTIONS, useDispatchEnabled } from "../hooks/useDispatch";
import { useIdLinkDispatch } from "./useIdLinkGate";

function stub(status: number) {
  const fn = vi.fn(async () => new Response(JSON.stringify({ acts: [], total: 0 }), { status }));
  vi.stubGlobal("fetch", fn);
  return fn;
}

const client = () => new QueryClient({ defaultOptions: { queries: { retry: false } } });
const provider = (qc: QueryClient) => ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("useIdLinkDispatch", () => {
  it("reads false and issues no request without a QueryClient", async () => {
    const fetchFn = stub(200);
    const { result } = renderHook(() => useIdLinkDispatch());
    await new Promise((r) => setTimeout(r, 30));
    expect(result.current).toBe(false);
    expect(fetchFn).not.toHaveBeenCalled();
  });

  it("reads true when the probe answers 200", async () => {
    stub(200);
    const { result } = renderHook(() => useIdLinkDispatch(), { wrapper: provider(client()) });
    await waitFor(() => expect(result.current).toBe(true));
  });

  it("reads false when the probe is refused", async () => {
    const fetchFn = stub(404);
    const { result } = renderHook(() => useIdLinkDispatch(), { wrapper: provider(client()) });
    await waitFor(() => expect(fetchFn).toHaveBeenCalled());
    expect(result.current).toBe(false);
  });

  it("shares one cache entry and one request with useDispatchEnabled", async () => {
    const fetchFn = stub(200);
    const qc = client();
    const { result } = renderHook(() => ({ a: useIdLinkDispatch(), b: useDispatchEnabled() }), { wrapper: provider(qc) });
    await waitFor(() => expect(result.current).toEqual({ a: true, b: true }));
    expect(fetchFn).toHaveBeenCalledTimes(1);
    expect(qc.getQueryCache().findAll({ queryKey: DISPATCH_PROBE_KEY }).length).toBe(1);
  });

  it("both hooks use the one exported options object", () => {
    expect(DISPATCH_PROBE_OPTIONS.queryKey).toBe(DISPATCH_PROBE_KEY);
    expect(DISPATCH_PROBE_OPTIONS.staleTime).toBe(Infinity);
  });
});
