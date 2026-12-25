import { describe, expect, it } from "vitest";
import { NARROW_SIDE_MIN_PX, deskRoom, sideHidden, sidePercent } from "./room";
import { effectiveCollapsed } from "./useDesk";
import { presetState } from "./presets";

describe("deskRoom - how many side panels a window has room for", () => {
  it("leaves the reference windows alone", () => {
    expect(deskRoom(1280)).toBe("wide");
    expect(deskRoom(1440)).toBe("wide");
    expect(deskRoom(1920)).toBe("wide");
  });
  it("one panel at 1024, none unasked below 960", () => {
    expect(deskRoom(1024)).toBe("one-side");
    expect(deskRoom(960)).toBe("one-side");
    expect(deskRoom(900)).toBe("code-only");
  });
});

describe("sideHidden", () => {
  it("a wide window follows the saved desk and nothing else", () => {
    expect(sideHidden("wide", "dock", "rail", false)).toBe(false);
    expect(sideHidden("wide", null, "dock", true)).toBe(true);
  });
  it("the inspector gives way first, then the tree", () => {
    expect(sideHidden("one-side", null, "rail", false)).toBe(true);
    expect(sideHidden("one-side", null, "dock", false)).toBe(false);
    expect(sideHidden("code-only", null, "dock", false)).toBe(true);
  });
  it("a tree the operator had put away stays away", () => {
    expect(sideHidden("one-side", null, "dock", true)).toBe(true);
  });
  it("opening one side puts the other away, whatever the saved desk says", () => {
    for (const room of ["one-side", "code-only"] as const) {
      expect(sideHidden(room, "rail", "rail", true)).toBe(false);
      expect(sideHidden(room, "rail", "dock", false)).toBe(true);
      expect(sideHidden(room, "none", "dock", false)).toBe(true);
      expect(sideHidden(room, "none", "rail", false)).toBe(true);
    }
  });
});

describe("sidePercent", () => {
  it("keeps the saved share while there is room", () => {
    expect(sidePercent("wide", 18, 1200)).toBe(18);
  });
  it("a side on its own is wide enough to read", () => {
    expect((sidePercent("one-side", 18, 944) / 100) * 944).toBeCloseTo(NARROW_SIDE_MIN_PX, 5);
    expect(sidePercent("one-side", 30, 944)).toBe(30);
  });
  it("an unknown width changes nothing", () => {
    expect(sidePercent("one-side", 18, 0)).toBe(18);
  });
});

describe("effectiveCollapsed in a narrow window", () => {
  const desk = presetState("read");
  it("zoom and focus still come first", () => {
    expect(effectiveCollapsed(desk, "rail", "full", "rail", "one-side", null)).toBe(false);
    expect(effectiveCollapsed(desk, "dock", "focus", null, "one-side", "dock")).toBe(true);
  });
  it("the drawer never depends on the width", () => {
    expect(effectiveCollapsed(desk, "drawer", "full", null, "one-side", "rail")).toBe(true);
    expect(
      effectiveCollapsed(presetState("review"), "drawer", "full", null, "code-only", null),
    ).toBe(false);
  });
  it("without a width it is the saved desk", () => {
    expect(effectiveCollapsed(desk, "rail", "full", null)).toBe(false);
  });
});
