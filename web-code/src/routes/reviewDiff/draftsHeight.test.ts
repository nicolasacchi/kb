import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { draftsPadding } from "./draftsHeight";

describe("draftsPadding (DK-CODEREV-B)", () => {
  it.each([
    [null, "0px"],
    [0, "0px"],
    [-12, "0px"],
    [Number.NaN, "0px"],
    [Number.POSITIVE_INFINITY, "0px"],
    [96, "96px"],
    [96.2, "97px"],
    [620, "620px"],
  ])("%s -> %s", (h, out) => {
    expect(draftsPadding(h as number | null)).toBe(out);
  });
});

describe("drafts tray padding source (DK-CODEREV-B)", () => {
  const desk = readFileSync(fileURLToPath(new URL("../../styles/desk/review-diff.css", import.meta.url)), "utf8");
  it("the desktop sheet reserves the measured height, not the tray's 60vh maximum", () => {
    expect(desk).not.toContain("min(60vh, 620px)");
    expect(desk).toMatch(/\.kbc-rdiff--drafts-open \.kbc-rdiff__body\s*\{[^}]*var\(--rdiff-drafts-h/);
  });
  it("the hook publishes the property the sheet reads", () => {
    const hook = readFileSync(fileURLToPath(new URL("./draftsHeight.ts", import.meta.url)), "utf8");
    expect(hook).toContain('"--rdiff-drafts-h"');
    expect(hook).toContain("ResizeObserver");
    expect(hook).toContain("disconnect()");
  });
});
