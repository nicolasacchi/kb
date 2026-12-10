import { describe, expect, it } from "vitest";
import { trailMark } from "./TrailIndicator";

// DK-CODE-A - the bar shows the mode as a state SHAPE (never colour alone):
// recording is the working mark, paused the idle ring, off draws nothing.
describe("trailMark", () => {
  it("maps the three modes to a StateMark state", () => {
    expect(trailMark("recording")).toBe("working");
    expect(trailMark("paused")).toBe("idle");
    expect(trailMark("off")).toBeNull();
  });
});
