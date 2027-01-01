// @vitest-environment jsdom
//
// The number of the Now tab keeps this hook mounted for as long as the rail is
// open, so what it asks for is what every session event costs the terminal page.
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TermRailContext, type TermRailContextValue } from "./rail/context";
import { useTermProject } from "./useTermProject";

const SID = "0a1b2c3d-0000-4000-8000-000000000001";
let urls: string[] = [];
let pending = false;

const json = (body: unknown) => ({ ok: true, status: 200, json: async () => body }) as Response;

beforeEach(() => {
  urls = [];
  pending = false;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: unknown) => {
      const url = String(input);
      urls.push(url.slice(url.indexOf("/api/")));
      if (url.endsWith("/card")) {
        return json({ session_id: SID, capture_pending: pending, summary: { project_slug: "demo" } });
      }
      return json({ session_id: SID, project_slug: "demo", source_relative: "sessions/x.html" });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount(rail: Partial<TermRailContextValue> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: SID, cwd: "/work/demo", ...rail }}>
        {children}
      </TermRailContext.Provider>
    </QueryClientProvider>
  );
  return { qc, view: renderHook(() => useTermProject(), { wrapper }) };
}

describe("useTermProject", () => {
  it("reads the card and the session's own row, nothing else", async () => {
    const { view } = mount();
    await waitFor(() => expect(view.result.current.state).toBe("captured"));
    await waitFor(() => expect(view.result.current.detail).not.toBeNull());
    expect(view.result.current.project).toBe("demo");
    expect(urls).toEqual([`/api/sessions/${SID}/card`, `/api/sessions/${SID}`]);
  });

  it("the session's detail key refreshes the row with one request", async () => {
    const { qc, view } = mount();
    await waitFor(() => expect(view.result.current.detail).not.toBeNull());
    urls = [];
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["session", SID] });
    });
    expect(urls).toEqual([`/api/sessions/${SID}`]);
  });

  it("the project the server names by the folder holds while the session is read, and after", async () => {
    const { view } = mount({ cwd: "/t/login", project: "my-app" });
    const seen = new Set<string | null>([view.result.current.project]);
    expect(view.result.current).toMatchObject({ named: true, loading: false });
    await waitFor(() => {
      seen.add(view.result.current.project);
      expect(view.result.current.detail).not.toBeNull();
    });
    seen.add(view.result.current.project);
    expect([...seen]).toEqual(["my-app"]);
  });

  it("a session that is only guessed does not change the project of the folder", async () => {
    for (const [rail, project] of [
      [{ cwd: "/t/login", project: "my-app" }, "my-app"],
      [{ cwd: "/t/login" }, "login"],
    ] as const) {
      const { view } = mount({ ...rail, presumed: true });
      await waitFor(() => expect(view.result.current.detail).not.toBeNull());
      expect(view.result.current.project).toBe(project);
      cleanup();
    }
  });

  it("asks for no row while the session has no capture", async () => {
    pending = true;
    const { view } = mount();
    await waitFor(() => expect(view.result.current.state).toBe("pending"));
    expect(view.result.current.project).toBe("demo");
    expect(urls).toEqual([`/api/sessions/${SID}/card`]);
  });
});
