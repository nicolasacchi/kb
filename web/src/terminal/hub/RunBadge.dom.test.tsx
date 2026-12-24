// @vitest-environment jsdom
//
// TERMUI — the run-state pill: the word of every state, the elapsed time only
// when both `since` and `now` are known, and one announcement of the state.
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen, within } from "@testing-library/react";
import { RunBadge } from "./RunBadge";
import { RUN_LABEL, RUN_STATES } from "./runState";

afterEach(cleanup);

const NOW = 1_000_000_000_000; // epoch ms
const SINCE = NOW / 1000 - 5 * 60; // unix seconds, five minutes ago

const badge = (): HTMLElement => screen.getByTestId("run-badge");
const age = (): string | null => badge().querySelector(".kb-runbadge__age")?.textContent ?? null;

describe("RunBadge", () => {
  it("shows the mark and the word of every run state, tagged with data-run", () => {
    for (const run of RUN_STATES) {
      const { unmount } = render(<RunBadge run={run} />);
      expect(badge().getAttribute("data-run"), run).toBe(run);
      expect(badge().querySelector(".kb-runbadge__word")?.textContent, run).toBe(RUN_LABEL[run]);
      expect(badge().querySelector(".kb-statemark")?.getAttribute("data-state"), run).toBe(run);
      expect(badge().textContent, run).toBe(RUN_LABEL[run]);
      unmount();
    }
  });

  it("shows the elapsed time only when since and now are both known", () => {
    const { rerender } = render(<RunBadge run="working" since={SINCE} />);
    expect(age()).toBeNull();
    rerender(<RunBadge run="working" now={NOW} />);
    expect(age()).toBeNull();
    rerender(<RunBadge run="working" since={null} now={NOW} />);
    expect(age()).toBeNull();
    // An unknown start reported as 0 is not "56 years in state".
    rerender(<RunBadge run="working" since={0} now={NOW} />);
    expect(age()).toBeNull();
    expect(badge().textContent).toBe("working");

    rerender(<RunBadge run="working" since={SINCE} now={NOW} />);
    expect(age()).toBe("5m");
    expect(badge().textContent).toBe("working, 5m");
  });

  it("the elapsed time follows the caller's clock", () => {
    const { rerender } = render(<RunBadge run="stalled" since={SINCE} now={NOW} />);
    expect(age()).toBe("5m");
    rerender(<RunBadge run="stalled" since={SINCE} now={NOW + 2 * 3600 * 1000} />);
    expect(age()).toBe("2h");
  });

  it("compact drops the visible word but keeps it in the accessible name", () => {
    render(
      <a href="#t">
        <RunBadge run="needs" since={SINCE} now={NOW} compact />
      </a>,
    );
    expect(badge().querySelector(".kb-runbadge__word")).toBeNull();
    expect(badge().querySelector(".kb-runbadge__sr")?.textContent).toBe("needs you");
    expect(age()).toBe("5m");
    expect(screen.getByRole("link", { name: /^needs you\s*,\s*5m$/ })).toBeTruthy();
  });

  it("announces the state once: the mark is hidden from assistive tech", () => {
    render(
      <a href="#t">
        <RunBadge run="working" />
      </a>,
    );
    // The mark is drawn, but it is not a second "working" in the name.
    expect(badge().querySelector(".kb-statemark")).not.toBeNull();
    expect(within(badge()).queryByRole("img")).toBeNull();
    expect(screen.getByRole("link", { name: "working" })).toBeTruthy();
  });

  it("keeps the caller's class beside its own", () => {
    render(<RunBadge run="idle" className="kb-row__state" />);
    expect(badge().classList.contains("kb-runbadge")).toBe(true);
    expect(badge().classList.contains("kb-row__state")).toBe(true);
  });
});
