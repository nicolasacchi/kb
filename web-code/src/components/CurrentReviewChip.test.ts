import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

vi.mock("../hooks/useActiveRepo", () => ({ useExplicitRepo: () => "x" }));
vi.mock("../hooks/useValidatedCurrentReview", () => ({
  useValidatedCurrentReview: () => ({ current: { id: "7", title: "A review title" } }),
}));

import CurrentReviewChip from "./CurrentReviewChip";

// DK-CODE-A - the bar chip is its own chip, not a door: no door classes, a
// named clear button, and the sheet variant (phone) is untouched.
describe("CurrentReviewChip", () => {
  const render = (variant: "bar" | "sheet") =>
    renderToStaticMarkup(createElement(MemoryRouter, null, createElement(CurrentReviewChip, { variant })));

  it("the bar chip wears the Spine chip class, never the door classes", () => {
    const out = render("bar");
    expect(out).toContain("kbc-spinechip");
    expect(out).not.toContain("kbc-topbar__chip");
    expect(out).not.toContain("kbc-topbar__door");
    expect(out).toContain("data-kbc-current-review-room-link");
    expect(out).toContain("Reviewing · A review title");
  });

  it("the clear X is a named button", () => {
    const out = render("bar");
    const clear = [...out.matchAll(/<button\b[^>]*>/g)].map((m) => m[0]).find((b) => b.includes("data-kbc-current-review-clear"));
    expect(clear).toContain('aria-label="Stop working this review"');
  });

  it("the sheet variant keeps its own markup", () => {
    const out = render("sheet");
    expect(out).toContain('data-kbc-current-review-chip="sheet"');
    expect(out).toContain("kbc-navsheet__row");
    expect(out).not.toContain("kbc-spinechip");
  });
});
