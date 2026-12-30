// @vitest-environment jsdom
//
// GSPA1 - the door to the Guests board in the phone More sheet exists only when
// /api/identity says the tier is on. With the tier off nothing of this unit is in the DOM of an existing page and no
// request is made.
// GSPA2 - with the tier on a door also reads the board's overview, once, for the count of drops that wait.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

let identity: unknown = null;
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => identity }));

import { GuestsNavRow, GuestsSettingsRow } from "./GuestsDoors";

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

function mount() {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter>
        <GuestsNavRow onNavigate={() => {}} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("the Guests doors", () => {
  it.each([
    ["identity not loaded yet", null],
    ["an older daemon that sends no guest field", { user: "nik" }],
    ["a test mock with an empty object", {}],
    ["the tier off", { guest: { enabled: false, admitted: false } }],
    ["the tier off even for an admitted caller", { guest: { enabled: false, admitted: true } }],
  ])("render nothing at all: %s", (_name, id) => {
    identity = id;
    const { container } = mount();
    expect(container.innerHTML).toBe("");
    expect(screen.queryByTestId("navlist-guests")).toBeNull();
  });

  it("render the More row when the tier is on, to /guests", () => {
    identity = { guest: { enabled: true, admitted: false } };
    mount();
    expect(screen.getByTestId("navlist-guests").getAttribute("href")).toBe("/guests");
    expect(screen.getByTestId("navlist-guests").textContent).toBe("Guests");
  });

  it("make no request with the tier off", () => {
    identity = { guest: { enabled: false, admitted: false } };
    mount();
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  const overview = (n: number) =>
    new Response(JSON.stringify({ state: "mounted", pending_drops: n, grants: [], reach: [] }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });

  it("with the tier on read only the overview, without the intent header, and show the count", async () => {
    identity = { guest: { enabled: true, admitted: true } };
    fetchSpy.mockImplementation(async () => overview(3));
    mount();
    await waitFor(() => expect(screen.getByTestId("guests-waiting-count").textContent).toBe("3"));
    expect(screen.getByTestId("navlist-guests").getAttribute("aria-label")).toBe("Guests, 3 drops wait for you");
    const urls = fetchSpy.mock.calls.map((c) => new URL(String(c[0]), "http://daemon.test").pathname);
    expect(new Set(urls)).toEqual(new Set(["/api/guest"]));
    for (const c of fetchSpy.mock.calls) {
      expect(new Headers((c[1] as RequestInit | undefined)?.headers).has("x-kb-intent")).toBe(false);
    }
  });

  it("show no count and no extra label when nothing waits", async () => {
    identity = { guest: { enabled: true, admitted: true } };
    fetchSpy.mockImplementation(async () => overview(0));
    mount();
    await waitFor(() => expect(fetchSpy).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByTestId("guests-waiting-count")).toBeNull();
    expect(screen.getByTestId("navlist-guests").getAttribute("aria-label")).toBeNull();
  });
});

// ELSEWHERE - its place on every device.
describe("the Guests row in Settings", () => {
  const show = () =>
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <MemoryRouter>
          <GuestsSettingsRow />
        </MemoryRouter>
      </QueryClientProvider>,
    );

  it("is not there, and asks nothing, with the tier off", () => {
    identity = { guest: { enabled: false, admitted: true } };
    expect(show().container.innerHTML).toBe("");
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("says what it is for, and how many drops wait", async () => {
    identity = { guest: { enabled: true, admitted: true } };
    fetchSpy.mockImplementation(async () =>
      new Response(JSON.stringify({ state: "mounted", pending_drops: 2, grants: [], reach: [] }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    const { container } = show();
    expect((await screen.findByTestId("guests-waiting-count")).textContent).toBe("2");
    const link = screen.getByTestId("settings-guests");
    expect(link.getAttribute("href")).toBe("/guests");
    expect(link.getAttribute("aria-label")).toBe("Guests, 2 drops wait for you");
    expect(container.textContent).toContain("who holds a key, and the stop button");
  });
});
