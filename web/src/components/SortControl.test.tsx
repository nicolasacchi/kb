// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import SortControl from "./SortControl";
import SearchSortControl from "./search/SearchSortControl";

afterEach(cleanup);

describe("SortControl direction glyph", () => {
  it("draws the words-only glyph button by default and flips the direction", () => {
    const onSort = vi.fn();
    const c = render(<SortControl sort="words" dir="desc" onSort={onSort} />);
    const btn = c.container.querySelector<HTMLButtonElement>(".sort-control__dir")!;
    expect(btn.textContent).toBe("↓");
    fireEvent.click(btn);
    expect(onSort).toHaveBeenCalledWith("words", "asc");
  });

  it("hideDir drops it (the phone sheet owns one icon toggle)", () => {
    const c = render(<SortControl sort="words" dir="desc" onSort={() => {}} hideDir />);
    expect(c.container.querySelector(".sort-control__dir")).toBeNull();
    expect(c.container.querySelector("select")).not.toBeNull();
  });
});

describe("SearchSortControl direction glyph", () => {
  it("draws it for words and progress, and hideDir drops it", () => {
    for (const sort of ["words", "progress"] as const) {
      const on = render(<SearchSortControl sort={sort} dir="desc" onSort={() => {}} />);
      expect(on.container.querySelector(".sort-control__dir")).not.toBeNull();
      on.unmount();
      const off = render(<SearchSortControl sort={sort} dir="desc" onSort={() => {}} hideDir />);
      expect(off.container.querySelector(".sort-control__dir")).toBeNull();
      off.unmount();
    }
  });
});
