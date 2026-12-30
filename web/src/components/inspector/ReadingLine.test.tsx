// @vitest-environment jsdom
//
// How far the reader is, in one sentence; where they stopped, to go on from; and the mark.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReadingSummary } from "../../api/reading";
import type { ReadMarkControl } from "../../hooks/useReadMark";
import ReadingLine from "./ReadingLine";

afterEach(cleanup);

const summary = {
  completion_pct: 80,
  read_pct: 55,
  active_ms_total: 75_000,
  visit_count: 2,
  stopped_at: null,
} as unknown as ReadingSummary;
const stoppedAt = (pct: number) =>
  ({ ...summary, stopped_at: { text: "Part two", section_id: "p2", pct } }) as unknown as ReadingSummary;
const mark = (state: ReadMarkControl["state"], by: ReadMarkControl["mark"] = null, toggle = () => undefined) => ({
  readMark: { state, mark: by, toggle } as ReadMarkControl,
});
const text = (c: HTMLElement) => c.querySelector(".kb-pinsp__reading")!.textContent!.replace(/\s+/g, " ").trim();

describe("ReadingLine", () => {
  it("says the state, the furthest point and the length in one sentence each", () => {
    const { container } = render(<ReadingLine readMin={21} progress={{ pct: 55, isDone: false }} summary={summary} {...mark("in_progress")} />);
    expect(text(container)).toBe("In progress. You reached 80%. About 21 min to read.");
  });

  it("takes the live progress when nothing is kept yet", () => {
    const { container } = render(<ReadingLine readMin={3} progress={{ pct: 12, isDone: false }} summary={null} {...mark("in_progress")} />);
    expect(text(container)).toContain("You reached 12%");
  });

  it("knows only the length where reading is not recorded", () => {
    const { container } = render(<ReadingLine readMin={3} summary={null} />);
    expect(text(container)).toBe("About 3 min to read.");
    expect(container.querySelector("button, .kb-pinsp__progress")).toBeNull();
  });

  it("keeps the room of the bar and the button while the state is on its way", () => {
    const { container } = render(<ReadingLine readMin={3} waiting />);
    expect(container.querySelector(".kb-pinsp__progress")).not.toBeNull();
    expect(container.querySelector(".kb-pinsp__marks")).not.toBeNull();
    expect(container.querySelector("button")).toBeNull();
  });

  it("goes to where the reader stopped", () => {
    const onJump = vi.fn();
    const { container } = render(
      <ReadingLine readMin={3} summary={stoppedAt(40)} {...mark("in_progress")} sections={[{ id: "p2" }]} onJump={onJump} />,
    );
    expect(container.querySelector(".kb-pinsp__readby--stop")!.textContent).toBe("You stopped at Part two.");
    fireEvent.click(container.querySelector('[data-kb-act="reading-stop"]')!);
    expect(onJump).toHaveBeenCalledWith("p2");
  });

  it("only names that place when its section is gone from the document", () => {
    const { container } = render(
      <ReadingLine readMin={3} summary={stoppedAt(40)} {...mark("in_progress")} sections={[{ id: "other" }]} onJump={() => undefined} />,
    );
    expect(container.querySelector(".kb-pinsp__readby--stop")!.textContent).toBe("You stopped at Part two.");
    expect(container.querySelector('[data-kb-act="reading-stop"]')).toBeNull();
  });

  it("names no such place without one, at the very start, nor once the document is read", () => {
    for (const [s, state] of [[summary, "in_progress"], [stoppedAt(0), "in_progress"], [stoppedAt(40), "read"]] as const) {
      const { container } = render(<ReadingLine readMin={3} summary={s} {...mark(state)} />);
      expect(container.querySelector(".kb-pinsp__readby--stop")).toBeNull();
      cleanup();
    }
  });

  it("marked unread it shows no percentage and no stopping place, and offers Mark as read", () => {
    const toggle = vi.fn();
    const { container } = render(
      <ReadingLine readMin={3} progress={{ pct: 80, isDone: false }} summary={stoppedAt(40)} {...mark("unread", "unread", toggle)} />,
    );
    expect(container.textContent).not.toContain("%");
    expect(container.textContent).not.toContain("Part two");
    expect(screen.getByRole("status").textContent).toBe("Unread (marked by you)");
    const button = screen.getByRole("button", { name: "Mark as read" });
    expect(button.className).toContain("kb-panel__btn--main");
    fireEvent.click(button);
    expect(toggle).toHaveBeenCalledTimes(1);
  });

  it("once read, the way back is a quiet button", () => {
    render(<ReadingLine readMin={3} summary={summary} {...mark("read")} />);
    expect(screen.getByRole("button", { name: "Mark as unread" }).className).toContain("kb-panel__btn--quiet");
  });
});
