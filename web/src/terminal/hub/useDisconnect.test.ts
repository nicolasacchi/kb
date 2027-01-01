// HUBSWITCH — where disconnecting the terminal on screen leads, and which row takes the focus.
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("../enginePool", () => import("./openTestKit"));

import { closedIds, hold, resetOpen, setLastShown } from "./openTestKit";
import { fromHubState } from "./termHub";
import { disconnectShown, rowBeside } from "./useDisconnect";

afterEach(() => resetOpen());

describe("disconnectShown", () => {
  it("opens the terminal looked at last and replaces the closed page's entry", () => {
    hold(["a", "b", "c"]);
    setLastShown("c");
    const navigate = vi.fn();
    expect(disconnectShown("a", navigate, null)).toBe("c");
    expect(closedIds()).toEqual(["a"]);
    expect(navigate.mock.calls).toEqual([["/terminals/c", { replace: true, state: null }]]);
  });

  it("keeps the depth back to the hub: replacing an entry adds none", () => {
    setLastShown("c");
    const navigate = vi.fn();
    disconnectShown("a", navigate, fromHubState(3));
    expect(navigate.mock.calls).toEqual([["/terminals/c", { replace: true, state: fromHubState(3) }]]);
  });

  it("in a window of one project only its own ones follow; without one it leads to the list", () => {
    hold(["a", "b", "c"]);
    setLastShown("c");
    const navigate = vi.fn();
    expect(disconnectShown("a", navigate, null, (id) => id === "a")).toBeNull();
    expect(navigate.mock.calls).toEqual([["/terminals", { replace: true }]]);
  });

  it("with no other open terminal it leads to the hub, back to the entry it came from when there is one", () => {
    const navigate = vi.fn();
    expect(disconnectShown("a", navigate, null)).toBeNull();
    disconnectShown("a", navigate, fromHubState(2));
    expect(navigate.mock.calls).toEqual([["/terminals", { replace: true }], [-2]]);
  });
});

describe("rowBeside", () => {
  it("is the row after, else the one before, else none", () => {
    expect(rowBeside(["a", "b", "c"], "a")).toBe("b");
    expect(rowBeside(["a", "b", "c"], "c")).toBe("b");
    expect(rowBeside(["a"], "a")).toBeNull();
    expect(rowBeside(["a"], "z")).toBeNull();
  });
});
