// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useNavigate, type NavigateFunction } from "react-router-dom";
import PageCounter, { PAGE_SETTLE_MS } from "./PageCounter";
import { setSafeMode } from "../../lib/safeMode";

let go: NavigateFunction;
function Nav() {
  go = useNavigate();
  return null;
}

const post = vi.fn<(url: string, init: RequestInit) => Promise<Response>>();

let client: QueryClient;

function mount(path: string, corporaKnown = true) {
  client = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity, retry: false } } });
  if (corporaKnown) client.setQueryData(["kbs"], []);
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[path]}>
        <PageCounter />
        <Nav />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

async function wait(ms = PAGE_SETTLE_MS): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

async function to(path: string): Promise<void> {
  await act(async () => {
    await go(path);
  });
}

const sent = () =>
  post.mock.calls
    .filter(([url]) => url === "/api/metrics/page")
    .map(([, init]) => JSON.parse(String(init.body)).page as string);

function visibility(state: "visible" | "hidden") {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
}

beforeEach(() => {
  vi.useFakeTimers();
  post.mockReset();
  post.mockResolvedValue(new Response(null, { status: 204 }));
  vi.stubGlobal("fetch", post);
  visibility("visible");
});

afterEach(() => {
  cleanup();
  client.clear();
  setSafeMode(false);
  Reflect.deleteProperty(navigator, "webdriver");
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("PageCounter", () => {
  it("sends a word and the device, once, after the page stayed", async () => {
    mount("/sessions");
    await wait(PAGE_SETTLE_MS - 1);
    expect(post).not.toHaveBeenCalled();
    await wait(1);
    await wait();
    expect(post).toHaveBeenCalledTimes(1);
    const [url, init] = post.mock.calls[0];
    expect(url).toBe("/api/metrics/page");
    expect(init.method).toBe("POST");
    expect(init.keepalive).toBe(true);
    expect((init.headers as Record<string, string>)["X-Requested-By"]).toBe("kb-spa");
    expect(JSON.parse(String(init.body))).toEqual({ page: "worklog", device: "computer" });
  });

  it("says phone at a phone's width", async () => {
    vi.stubGlobal(
      "matchMedia",
      vi.fn(() => ({ matches: true, addEventListener: () => {}, removeEventListener: () => {} })),
    );
    mount("/inbox");
    await wait();
    expect(JSON.parse(String(post.mock.calls[0][1].body))).toEqual({ page: "inbox", device: "phone" });
  });

  it("sends nothing for a query change, and again for another document", async () => {
    mount("/search");
    await wait();
    await to("/search?q=private+words");
    await wait();
    expect(sent()).toEqual(["search"]);
    await to("/a/notes/one.html");
    await wait();
    await to("/a/notes/two.html");
    await wait();
    expect(sent()).toEqual(["search", "document", "document"]);
    expect(JSON.stringify(post.mock.calls)).not.toContain("private");
    expect(JSON.stringify(post.mock.calls)).not.toContain("one.html");
  });

  it("counts a redirect once", async () => {
    mount("/");
    await wait(100);
    await to("/?kb=notes");
    await wait();
    expect(sent()).toEqual(["library"]);
  });

  it("counts a slow start on the remembered corpus once", async () => {
    // The list of corpora is still on its way; every request hangs.
    post.mockImplementation(() => new Promise<Response>(() => {}));
    mount("/", false);
    await wait(5 * PAGE_SETTLE_MS);
    expect(sent()).toEqual([]);
    await act(async () => {
      client.setQueryData(["kbs"], []);
      await go("/?kb=notes");
    });
    await wait();
    expect(sent()).toEqual(["library"]);
  });

  it("counts a bare front page once the list of corpora is there", async () => {
    post.mockImplementation(() => new Promise<Response>(() => {}));
    mount("/", false);
    await wait();
    await act(async () => {
      client.setQueryData(["kbs"], []);
      await vi.advanceTimersByTimeAsync(10);
    });
    await wait();
    expect(sent()).toEqual(["front"]);
  });

  it("waits for the tab to be seen", async () => {
    visibility("hidden");
    mount("/memory");
    await wait();
    expect(post).not.toHaveBeenCalled();
    visibility("visible");
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await wait();
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await wait();
    expect(sent()).toEqual(["memory"]);
  });

  it("sends nothing under an automated browser", async () => {
    Object.defineProperty(navigator, "webdriver", { configurable: true, get: () => true });
    mount("/memory");
    await wait();
    expect(post).not.toHaveBeenCalled();
  });

  it("sends nothing in safe mode", async () => {
    setSafeMode(true);
    mount("/memory");
    await wait();
    expect(post).not.toHaveBeenCalled();
  });

  it("does nothing visible when the beacon fails", async () => {
    const error = vi.spyOn(console, "error");
    post.mockRejectedValue(new Error("offline"));
    const { container } = mount("/memory");
    await wait();
    await wait();
    expect(post).toHaveBeenCalledTimes(1);
    expect(container.innerHTML).toBe("");
    expect(error).not.toHaveBeenCalled();
    error.mockRestore();
  });
});
