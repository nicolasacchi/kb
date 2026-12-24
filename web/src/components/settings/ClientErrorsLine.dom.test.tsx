// @vitest-environment jsdom
//
// BPH-B2: the Settings "Browser errors" line over GET /api/client-errors --
// none, some (with the expander), and a failed fetch.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import ClientErrorsLine, { summarize } from "./ClientErrorsLine";

function entry(over: Record<string, unknown> = {}) {
  return {
    fingerprint: "abc123abc123",
    kind: "root",
    label: "shell",
    name: "TypeError",
    message: "x is undefined",
    stack: "",
    component_stack: "",
    build_sha: "deadbee",
    path: "/search",
    ua_family: "chrome",
    at_unix: Math.floor(Date.now() / 1000) - 60,
    count: 1,
    ...over,
  };
}

function stub(status: number, body: unknown) {
  vi.stubGlobal(
    "fetch",
    vi.fn(
      async () =>
        new Response(JSON.stringify(body), {
          status,
          headers: { "Content-Type": status < 400 ? "application/json" : "application/problem+json" },
        }),
    ),
  );
}

function mount() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <ClientErrorsLine />
    </QueryClientProvider>,
  );
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("ClientErrorsLine", () => {
  it("says none when the ring is empty", async () => {
    stub(200, { schema: "kb-client-errors/1", since_boot: { total: 0, distinct: 0, by_kind: {} }, errors: [] });
    mount();
    expect(await screen.findByText("Browser errors: none")).toBeTruthy();
  });

  it("counts the last hour, names the newest, and lists entries in the expander", async () => {
    const now = Math.floor(Date.now() / 1000);
    stub(200, {
      schema: "kb-client-errors/1",
      since_boot: { total: 3, distinct: 2, by_kind: { root: 2, window: 1 } },
      errors: [
        entry({ kind: "window", label: "w", message: "newest", at_unix: now - 30 }),
        entry({ at_unix: now - 600 }),
        entry({ at_unix: now - 7200, message: "old" }),
      ],
    });
    mount();
    const summary = await screen.findByText(/Browser errors: 2 in the last hour \(last: window, \d\d:\d\d\)/);
    expect(summary).toBeTruthy();
    expect(screen.getAllByRole("listitem")).toHaveLength(3);
    expect(screen.getByText(/newest/)).toBeTruthy();
  });

  it("shows an unavailable line when the fetch fails", async () => {
    stub(500, { type: "about:blank", title: "boom", detail: "ring unreadable" });
    mount();
    expect(await screen.findByText(/Browser errors: unavailable \(.*ring unreadable.*\)/)).toBeTruthy();
  });

  it("summarize: only-old entries read as none in the last hour", () => {
    const now = 1_800_000_000;
    const text = summarize([entry({ at_unix: now - 9000 }) as never], now);
    expect(text).toMatch(/^Browser errors: none in the last hour \(last: root, \d\d:\d\d\)$/);
  });
});
