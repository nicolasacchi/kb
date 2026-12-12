import { describe, expect, it } from "vitest";
import { captureFailureText, freshnessText } from "../rail/conversationRows";
import { gapLine, liveText, tailFooterText } from "./tailText";

const NOW = 1_700_000_100_000;

describe("tail footer", () => {
  it("says Live alone within two seconds, then seconds, then minutes behind", () => {
    expect(liveText(1_700_000_100, NOW)).toBe("Live");
    expect(liveText(1_700_000_099, NOW)).toBe("Live");
    expect(liveText(1_700_000_095, NOW)).toBe("Live - 5 s behind");
    expect(liveText(1_700_000_000, NOW)).toBe("Live - 1 min behind");
    expect(liveText(1_700_000_200, NOW)).toBe("Live");
  });

  it("working with the tail answered reads live; the idle capture text is untouched", () => {
    const idle = freshnessText("1699999000-5", NOW);
    expect(tailFooterText("working", "In progress", { asOfUnix: 1_700_000_097 }, true, NOW)).toBe("Live - 3 s behind");
    expect(tailFooterText("idle", idle, { asOfUnix: 1_700_000_097 }, false, NOW)).toBe(idle);
    expect(tailFooterText("stale", idle, { asOfUnix: 1_700_000_097 }, false, NOW)).toBe(idle);
  });

  it("a refused capture keeps its text and adds that the live tail is on", () => {
    const refused = captureFailureText({ state: "refused", reason: "over_cap" }, "1699999000-5", NOW);
    expect(tailFooterText("capture-refused", refused, { asOfUnix: 1 }, true, NOW)).toBe(`${refused}. Live tail on`);
    expect(tailFooterText("capture-refused", refused, { asOfUnix: 1 }, false, NOW)).toBe(refused);
  });

  it("an unavailable tail leaves every text byte for byte", () => {
    for (const kind of ["working", "idle", "stale", "stalled", "blocked", "capture-refused"] as const) {
      expect(tailFooterText(kind, "base text", null, true, NOW)).toBe("base text");
    }
  });

  it("stalled and blocked keep their own words even with the tail on", () => {
    expect(tailFooterText("stalled", "stalled? x", { asOfUnix: 1 }, true, NOW)).toBe("stalled? x");
    expect(tailFooterText("blocked", "Claude is waiting", { asOfUnix: 1 }, true, NOW)).toBe("Claude is waiting");
  });

  it("the gap line names a count only when it has one", () => {
    expect(gapLine(3)).toBe("At least 3 newer turns not shown until the next capture");
    expect(gapLine(1)).toBe("At least 1 newer turn not shown until the next capture");
    expect(gapLine(0)).toBe("Newer turns are not shown until the next capture");
  });
});
