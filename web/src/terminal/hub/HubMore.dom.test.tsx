// @vitest-environment jsdom
//
// The boards and Dispatch left the Worklog, so the Terminals page is their door: behind "..." on a computer, in the
// More sheet on a phone. (Guests has its own in Settings and in the phone's menu: components/guests/GuestsDoors.)
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";

const m = vi.hoisted(() => ({ dispatch: true }));
vi.mock("../../hooks/useDispatch", async (o) => ({
  ...(await o<typeof import("../../hooks/useDispatch")>()),
  useDispatchEnabled: () => m.dispatch,
}));

import { HubMore, MoreItems } from "./HubMore";

const Where = () => <output data-testid="where">{useLocation().pathname}</output>;

afterEach(() => {
  cleanup();
  m.dispatch = true;
});

describe.each(["computer", "phone"])("the doors from the Terminals page, on a %s", (kind) => {
  const open = (): void => {
    render(
      <MemoryRouter initialEntries={["/terminals"]}>
        {kind === "computer" ? <HubMore /> : <MoreItems leave={(then) => then()} />}
        <Where />
      </MemoryRouter>,
    );
    if (kind === "computer") fireEvent.click(screen.getByTestId("hub-more"));
  };

  it.each([
    ["hub-before-off", "Before you switch off", "/terminals/_before-off"],
    ["hub-boards", "Boards", "/slates"],
    ["hub-dispatch", "Dispatch", "/dispatch"],
  ])("%s is there with its name and leads to its page", (id, name, to) => {
    open();
    const door = screen.getByTestId(id);
    expect(door.textContent).toBe(name);
    fireEvent.click(door);
    expect(screen.getByTestId("where").textContent).toBe(to);
  });

  it("offers Dispatch only where it is on", () => {
    m.dispatch = false;
    open();
    expect(screen.getByTestId("hub-boards")).toBeTruthy();
    expect(screen.queryByTestId("hub-dispatch")).toBeNull();
  });
});
