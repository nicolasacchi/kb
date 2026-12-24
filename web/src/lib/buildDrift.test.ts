import { describe, expect, it } from "vitest";
import { buildDrift } from "./buildDrift";

describe("buildDrift", () => {
  it("equal shas are same", () => expect(buildDrift("abc123", "abc123")).toBe("same"));
  it("different shas are drift", () => expect(buildDrift("abc123", "def456")).toBe("drift"));
  it("-dirty on either side compares on the base sha", () => {
    expect(buildDrift("abc123-dirty", "abc123")).toBe("same");
    expect(buildDrift("abc123", "abc123-dirty")).toBe("same");
    expect(buildDrift("abc123-dirty", "def456")).toBe("drift");
  });
  it("an SPA-overlay hotfix stamp compares on the daemon sha it was cut from", () => {
    expect(buildDrift("abc123def456+spa.0123456789ab", "abc123def456")).toBe("same");
    expect(buildDrift("abc123def456+spa.0123456789ab-dirty", "abc123def456")).toBe("same");
    expect(buildDrift("abc123def456+spa.0123456789ab", "fff000fff000")).toBe("drift");
  });
  it.each(["", "  ", "unknown", "0.0.0-dev", "unknown-dirty", null, undefined])(
    "a %j stamp on either side is unknown",
    (bad) => {
      expect(buildDrift(bad, "abc123")).toBe("unknown");
      expect(buildDrift("abc123", bad)).toBe("unknown");
    },
  );
  it("both unknown is unknown", () => expect(buildDrift("unknown", "0.0.0-dev")).toBe("unknown"));
});
