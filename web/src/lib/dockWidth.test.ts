import { describe, expect, it } from "vitest";
import { DOCK_MAX, DOCK_MIN, clampDock, dockForKey, dockMax } from "./dockWidth";

describe("dock width", () => {
  it("stays between its limits and never takes more than half the window", () => {
    expect(clampDock(100, 1440)).toBe(DOCK_MIN);
    expect(clampDock(900, 1440)).toBe(DOCK_MAX);
    expect(clampDock(600, 1000)).toBe(500);
    expect(dockMax(400)).toBe(DOCK_MIN);
  });

  it("the edge is the dock's left one: Left widens, Right narrows, Home and End are the limits", () => {
    expect(dockForKey("ArrowLeft", 360, 1440)).toBe(376);
    expect(dockForKey("ArrowRight", 360, 1440)).toBe(344);
    expect(dockForKey("ArrowRight", DOCK_MIN, 1440)).toBe(DOCK_MIN);
    expect(dockForKey("Home", 360, 1440)).toBe(DOCK_MIN);
    expect(dockForKey("End", 360, 1440)).toBe(DOCK_MAX);
    expect(dockForKey("j", 360, 1440)).toBeNull();
  });
});
