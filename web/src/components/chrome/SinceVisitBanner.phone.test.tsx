// @vitest-environment jsdom
//
// PH2-BAR - on a phone the since-visit strip is ONE row (message, section
// count, chevron) that opens a slim sheet with the section chips and the
// "View changes" / "History" verbs; dismiss stays a separate 44 px button.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { SinceVisitBannerView } from "./SinceVisitBanner";
import type { SinceVisitResponse } from "../../api/versions";

vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => true }));

beforeEach(() => sessionStorage.clear());
afterEach(cleanup);

const changed = {
  state: "changed",
  working_ts_unix: 900,
  last_visit_unix: 800,
  baseline: "last_visit",
  sections: [
    { id: "intro", title: "Intro", change: "modified", added: 2, removed: 1 },
    { id: "plan", title: "Plan", change: "added", added: 5, removed: 0 },
  ],
  memento: { version: { ref: "index:2" } },
} as unknown as SinceVisitResponse;

const noVersion = {
  state: "changed_no_delta",
  reason: "no_version",
  working_ts_unix: 901,
  last_visit_unix: 800,
  baseline: "last_visit",
  memento: { oldest_ts_unix: 700 },
} as unknown as SinceVisitResponse;

const banner = (data: SinceVisitResponse, extra = {}) =>
  render(<SinceVisitBannerView kb="k" id="a1" data={data} {...extra} />);

describe("SinceVisitBannerView on a phone", () => {
  it("is one row with the count, and the chips wait behind a tap", () => {
    const { container } = banner(changed, { onJumpSection: () => {} });
    const el = container.querySelector('[data-testid="since-visit-banner"]')!;
    expect(el.classList.contains("kb-since-visit--phone")).toBe(true);
    expect(el.querySelector(".kb-since-visit__count")!.textContent).toBe("2 sections");
    expect(el.querySelector(".kb-since-visit__chip")).toBeNull();
    fireEvent.click(el.querySelector(".kb-since-visit__row")!);
    expect(container.querySelectorAll("[data-kb-sheet] .kb-since-visit__chip")).toHaveLength(2);
  });

  it("a chip jumps and closes the sheet", () => {
    const onJumpSection = vi.fn();
    const { container } = banner(changed, { onJumpSection });
    fireEvent.click(container.querySelector(".kb-since-visit__row")!);
    fireEvent.click(container.querySelector("[data-kb-sheet] .kb-since-visit__chip")!);
    expect(onJumpSection).toHaveBeenCalledWith("intro");
    expect(container.querySelector("[data-kb-sheet]")).toBeNull();
  });

  it("View changes carries the ref; History carries null", () => {
    const onViewChanges = vi.fn();
    const first = banner(changed, { onViewChanges });
    fireEvent.click(first.container.querySelector(".kb-since-visit__row")!);
    const btn = Array.from(first.container.querySelectorAll("[data-kb-sheet] button")).find((b) =>
      b.textContent?.includes("View changes"),
    )!;
    fireEvent.click(btn);
    expect(onViewChanges).toHaveBeenCalledWith("index:2");
    cleanup();

    const second = banner(noVersion, { onViewChanges });
    fireEvent.click(second.container.querySelector(".kb-since-visit__row")!);
    const hist = Array.from(second.container.querySelectorAll("[data-kb-sheet] button")).find((b) =>
      b.textContent?.includes("History"),
    )!;
    fireEvent.click(hist);
    expect(onViewChanges).toHaveBeenLastCalledWith(null);
  });

  it("dismiss keeps its name, hides the strip and writes the session key", () => {
    const { container } = banner(changed);
    const x = container.querySelector<HTMLElement>('[aria-label="dismiss"]')!;
    fireEvent.click(x);
    expect(container.querySelector('[data-testid="since-visit-banner"]')).toBeNull();
    expect(sessionStorage.getItem("kb:since-visit-dismissed:k:a1:900")).toBe("1");
  });
});
