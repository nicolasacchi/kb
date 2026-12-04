// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { sessionCommitsKey, sessionFilesKey, useSessionCommits, useSessionFiles } from "./useSessionRefs";

function setup() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={qc}>{children}</QueryClientProvider>
  );
  return { qc, wrapper };
}
const stub = () =>
  vi.fn(async (u: unknown) => ({
    ok: true,
    status: 200,
    json: async () => (String(u).endsWith("/files") ? { files: [{ path: "a.rs" }] } : { commits: [{ sha: "abc" }] }),
  }));

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("useSessionRefs", () => {
  it("keys", () => {
    expect(sessionFilesKey("s")).toEqual(["sessions", "files", "s"]);
    expect(sessionCommitsKey("s")).toEqual(["sessions", "commits", "s"]);
  });

  it("enabled:false (or no sid) fires nothing", async () => {
    const f = stub();
    vi.stubGlobal("fetch", f);
    const { wrapper } = setup();
    renderHook(() => useSessionFiles("s", false), { wrapper });
    renderHook(() => useSessionCommits("s", false), { wrapper });
    renderHook(() => useSessionFiles(undefined, true), { wrapper });
    await new Promise<void>((r) => setTimeout(r, 10));
    expect(f).not.toHaveBeenCalled();
  });

  it("fetches files and commits from their routes", async () => {
    const f = stub();
    vi.stubGlobal("fetch", f);
    const { wrapper } = setup();
    const files = renderHook(() => useSessionFiles("s", true), { wrapper });
    const commits = renderHook(() => useSessionCommits("s", true), { wrapper });
    await waitFor(() => expect(files.result.current.data).toEqual([{ path: "a.rs" }]));
    await waitFor(() => expect(commits.result.current.data).toEqual([{ sha: "abc" }]));
    const urls = f.mock.calls.map((c) => String(c[0])).sort();
    expect(urls).toEqual(["/api/sessions/s/commits", "/api/sessions/s/files"]);
  });

  it("staleTime Infinity: a remount does not refetch", async () => {
    const f = stub();
    vi.stubGlobal("fetch", f);
    const { wrapper } = setup();
    const a = renderHook(() => useSessionFiles("s", true), { wrapper });
    await waitFor(() => expect(a.result.current.data).toBeDefined());
    a.unmount();
    const b = renderHook(() => useSessionFiles("s", true), { wrapper });
    await waitFor(() => expect(b.result.current.data).toBeDefined());
    expect(f).toHaveBeenCalledTimes(1);
  });
});
