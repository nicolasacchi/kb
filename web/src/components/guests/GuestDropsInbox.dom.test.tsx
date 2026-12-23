// @vitest-environment jsdom
//
// GSPA2 - the thin "Guest drops" section of /inbox: only with the tier on AND something pending, a count and a link
// to the board, no text a guest wrote; tier off means nothing in the DOM and no request.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

let identity: unknown = null;
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => identity }));

import { GuestDropsInbox } from "./GuestDropsInbox";

const fetchSpy = vi.fn();
beforeEach(() => {
  identity = null;
  fetchSpy.mockReset();
  vi.stubGlobal("fetch", fetchSpy);
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const overview = (n: number) =>
  new Response(JSON.stringify({ state: "mounted", pending_drops: n }), { status: 200, headers: { "content-type": "application/json" } });

function mount() {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter>
        <GuestDropsInbox />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("the inbox section for guest drops", () => {
  it.each([
    ["identity not loaded", null],
    ["no guest field", { user: "nik" }],
    ["the tier off", { guest: { enabled: false, admitted: true } }],
  ])("is nothing and asks for nothing: %s", async (_n, id) => {
    identity = id;
    const { container } = mount();
    await new Promise((r) => setTimeout(r, 20));
    expect(container.innerHTML).toBe("");
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("is nothing when the tier is on and nothing is pending", async () => {
    identity = { guest: { enabled: true, admitted: true } };
    fetchSpy.mockImplementation(async () => overview(0));
    const { container } = mount();
    await waitFor(() => expect(fetchSpy).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 20));
    expect(container.innerHTML).toBe("");
  });

  it("shows the count and a link to the board, and no text of a drop", async () => {
    identity = { guest: { enabled: true, admitted: true } };
    fetchSpy.mockImplementation(async () => overview(2));
    mount();
    const sec = await screen.findByTestId("inbox-guest-drops");
    expect(sec.textContent).toContain("2 drops wait for you");
    expect(screen.getByTestId("inbox-guest-drops-link").getAttribute("href")).toBe("/guests");
    const paths = fetchSpy.mock.calls.map((c) => new URL(String(c[0]), "http://daemon.test").pathname);
    expect(paths.every((p) => p === "/api/guest")).toBe(true);
  });
});
