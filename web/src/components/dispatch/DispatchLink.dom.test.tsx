// @vitest-environment jsdom
//
// The link to the Dispatch board in the Worklog of a caller without terminals: there only when dispatch answers 200.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { DispatchLink } from "./DispatchLink";

let probe = 200;

beforeEach(() => {
  probe = 200;
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      probe === 200
        ? new Response(JSON.stringify({ items: [], next_cursor: null }), { status: 200, headers: { "Content-Type": "application/json" } })
        : new Response(null, { status: probe }),
    ),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount() {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter>
        <DispatchLink />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("DispatchLink", () => {
  it("leads to the board", async () => {
    mount();
    expect((await screen.findByTestId("sessions-dispatch-link")).getAttribute("href")).toBe("/dispatch");
  });

  it("renders no DOM at all when dispatch is off", async () => {
    probe = 404;
    mount();
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByTestId("sessions-dispatch-link")).toBeNull();
  });
});
