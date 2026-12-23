// @vitest-environment jsdom
//
// GSPA1 - the two doors to the Guests board (the Worklog-head link and the phone More row) exist only when
// /api/identity says the tier is on, and neither makes a request: with the tier off nothing of this unit is in the
// DOM of an existing page, and no page but /guests reads /api/guest.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";

let identity: unknown = null;
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => identity }));

import { GuestsLink, GuestsNavRow } from "./GuestsDoors";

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
    <MemoryRouter>
      <GuestsLink />
      <GuestsLink phone />
      <GuestsNavRow onNavigate={() => {}} />
    </MemoryRouter>,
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
    expect(screen.queryByTestId("sessions-guests-link")).toBeNull();
    expect(screen.queryByTestId("navlist-guests")).toBeNull();
  });

  it("render the link, the phone link and the More row when the tier is on, all to /guests", () => {
    identity = { guest: { enabled: true, admitted: false } };
    mount();
    const links = screen.getAllByTestId("sessions-guests-link");
    expect(links).toHaveLength(2);
    expect(links[1].className).toContain("kb-guests-link--phone");
    for (const l of links) expect(l.getAttribute("href")).toBe("/guests");
    expect(screen.getByTestId("navlist-guests").getAttribute("href")).toBe("/guests");
    expect(screen.getByTestId("navlist-guests").textContent).toBe("Guests");
  });

  it("make no request, on or off: only the board itself reads /api/guest", () => {
    identity = { guest: { enabled: true, admitted: true } };
    mount();
    cleanup();
    identity = { guest: { enabled: false, admitted: false } };
    mount();
    expect(fetchSpy).not.toHaveBeenCalled();
  });
});
