// @vitest-environment jsdom
//
// Contents: a fold with a count, open unless it was closed by hand, which is kept.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import TopicsSection, { TOPICS_OPEN_KEY } from "./TopicsSection";

const items = [
  { id: "a", text: "Alpha", level: 1 },
  { id: "b", text: "Beta", level: 2 },
];
const show = (list = items, onJump: (id: string) => void = () => undefined) =>
  render(<TopicsSection items={list} activeId="b" onJump={onJump} />).container;

beforeEach(() => localStorage.clear());
afterEach(cleanup);

describe("TopicsSection", () => {
  it("renders nothing without headings, or with the title alone", () => {
    for (const list of [[], items.slice(0, 1)]) expect(show(list).innerHTML).toBe("");
  });

  it("is open, counts its rows, marks the one being read, and jumps", () => {
    const onJump = vi.fn();
    const c = show(items, onJump);
    expect(c.querySelector("summary")!.textContent).toBe("Contents (2)");
    const rows = c.querySelectorAll(".kb-pinsp__toc-row");
    expect(rows).toHaveLength(2);
    expect(rows[1]!.getAttribute("aria-current")).toBe("location");
    fireEvent.click(rows[0]!);
    expect(onJump).toHaveBeenCalledWith("a");
  });

  it("stays closed once closed, and open once opened again", () => {
    fireEvent.click(show().querySelector("summary")!);
    expect(localStorage.getItem(TOPICS_OPEN_KEY)).toBe("0");
    cleanup();
    const c = show();
    expect(c.querySelector(".kb-pinsp__toc")).toBeNull();
    fireEvent.click(c.querySelector("summary")!);
    expect(localStorage.getItem(TOPICS_OPEN_KEY)).toBe("1");
    expect(c.querySelector(".kb-pinsp__toc")).not.toBeNull();
  });
});
