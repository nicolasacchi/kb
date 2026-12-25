// @vitest-environment jsdom
//
// OL R2 — ONE reading line combining est. read time and "read by you"
// progress; `.kb-pinsp__readby` stays on it.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReadingSummary } from "../../api/reading";
import ReadingLine from "./ReadingLine";

afterEach(cleanup);

const summary = {
  completion_pct: 80,
  read_pct: 55,
  active_ms_total: 75_000,
  visit_count: 2,
  stopped_at: null,
} as unknown as ReadingSummary;

describe("ReadingLine", () => {
  it("puts est., the furthest point, the paced share, active and visits on one readby line", () => {
    const { container } = render(
      <ReadingLine readMin={21} progress={{ pct: 55, isDone: false }} summary={summary} />,
    );
    const lines = container.querySelectorAll(".kb-pinsp__readby");
    expect(lines).toHaveLength(1);
    const t = lines[0].textContent!.replace(/\s+/g, " ");
    expect(t).toContain("est. 21 min");
    expect(t).toContain("read up to 80%");
    expect(t).toContain("55% at reading pace");
    expect(t).toContain("active 1m 15s");
    expect(t).toContain("2 visits");
    expect(container.textContent).not.toContain("Read by you");
  });

  it("never begins a part with the separator, so a wrapped line does not either", () => {
    const { container } = render(<ReadingLine readMin={21} summary={summary} />);
    const parts = [...container.querySelectorAll(".kb-pinsp__reading-part")].map((p) => p.textContent!);
    expect(parts.length).toBeGreaterThan(2);
    for (const p of parts) expect(p.trimStart().startsWith("·")).toBe(false);
    expect(parts[parts.length - 1]!.trimEnd().endsWith("·")).toBe(false);
  });

  it("names no stop point at the very start, nor once the page is read", () => {
    const at = (pct: number) =>
      ({ ...summary, stopped_at: { text: "Part two", pct } }) as unknown as ReadingSummary;
    const start = render(<ReadingLine readMin={3} summary={at(0)} />);
    expect(start.container.querySelector(".kb-pinsp__readby--stop")).toBeNull();
    const read = render(
      <ReadingLine readMin={3} summary={at(40)} readMark={{ state: "read", mark: null, toggle: () => undefined }} />,
    );
    expect(read.container.querySelector(".kb-pinsp__readby--stop")).toBeNull();
  });

  it("falls back to the live progress when nothing is persisted", () => {
    const { container } = render(
      <ReadingLine readMin={3} progress={{ pct: 12, isDone: false }} summary={null} />,
    );
    const t = container.querySelector(".kb-pinsp__readby")!.textContent!;
    expect(t).toContain("read up to 12%");
    expect(t).not.toContain("reading pace");
  });

  it("marked unread it shows no percentage and no stop point, and offers Mark as read", () => {
    const toggle = vi.fn();
    const { container } = render(
      <ReadingLine
        readMin={3}
        progress={{ pct: 80, isDone: false }}
        summary={{ ...summary, stopped_at: { text: "Part two", pct: 40 } } as unknown as ReadingSummary}
        readMark={{ state: "unread", mark: "unread", toggle }}
      />,
    );
    expect(container.textContent).not.toContain("%");
    expect(container.textContent).not.toContain("Part two");
    expect(screen.getByRole("status").textContent).toBe("Unread (marked by you)");
    fireEvent.click(screen.getByRole("button", { name: "Mark as read" }));
    expect(toggle).toHaveBeenCalledTimes(1);
  });

  it("renders the stop line only when the summary has one", () => {
    const { container } = render(
      <ReadingLine
        readMin={3}
        summary={{ ...summary, stopped_at: { text: "Part two", pct: 40 } } as unknown as ReadingSummary}
      />,
    );
    expect(container.querySelector(".kb-pinsp__readby--stop")!.textContent).toContain(
      "Part two",
    );
  });
});
