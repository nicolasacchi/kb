// @vitest-environment jsdom
//
// DISP31 - the "N waiting" chip beside the sessions-head Dispatch link: rendered only when dispatch answers 200 AND
// something waits for a tap that can still be released; it links to the board narrowed to those acts.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { DispatchAct } from "../../api/dispatch";
import { DispatchLink } from "./DispatchLink";

const NOW = Math.floor(Date.now() / 1000);

function act(seq: number, over: Partial<DispatchAct> = {}): DispatchAct {
  return {
    seq,
    id: `d-${seq}`,
    at: NOW - 10,
    kind: "send",
    actor: { label: "claimed", kind: "session", id: "s-1", harness: "claude", strength: "claimed" },
    parent: null,
    depth: 0,
    root: `d-${seq}`,
    consent: "operator",
    state: "pending-operator",
    unconfirmed: false,
    text: "",
    expires_at: NOW + 200,
    ...over,
  };
}

let probe = 200;
let pending: DispatchAct[] = [];
const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

beforeEach(() => {
  probe = 200;
  pending = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: unknown) => {
      const url = String(input);
      if (probe !== 200) return new Response(null, { status: probe });
      if (url.includes("state=pending-operator")) return json(200, { items: pending, next_cursor: null });
      return json(200, { items: [], next_cursor: null });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount(phone = false) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <DispatchLink phone={phone} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("DispatchLink pending chip", () => {
  it("shows the count of releasable acts and links to /dispatch?pending=1", async () => {
    pending = [act(1), act(2), act(3, { expires_at: NOW - 1 }), act(4, { kind: "stop" })];
    mount();
    const chip = await screen.findByTestId("dispatch-pending-chip");
    expect(chip.textContent).toContain("3");
    expect(chip.getAttribute("href")).toBe("/dispatch?pending=1");
    expect(chip.getAttribute("aria-label")).toBe("3 dispatch acts wait for you");
    expect(screen.getByTestId("sessions-dispatch-link").getAttribute("href")).toBe("/dispatch");
  });

  it("uses the singular for one and renders nothing extra for none", async () => {
    pending = [act(1)];
    mount(true);
    const chip = await screen.findByTestId("dispatch-pending-chip");
    expect(chip.getAttribute("aria-label")).toBe("1 dispatch act waits for you");
    expect(chip.className).toContain("kb-dispatch-link--phone");
    cleanup();
    pending = [act(1, { expires_at: NOW - 5 })];
    mount();
    await screen.findByTestId("sessions-dispatch-link");
    await waitFor(() => expect(screen.queryByTestId("dispatch-pending-chip")).toBeNull());
  });

  it("renders no DOM at all when dispatch is off", async () => {
    probe = 404;
    pending = [act(1)];
    mount();
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByTestId("sessions-dispatch-link")).toBeNull();
    expect(screen.queryByTestId("dispatch-pending-chip")).toBeNull();
  });
});
