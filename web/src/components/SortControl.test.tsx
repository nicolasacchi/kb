// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import SortControl from "./SortControl";
import SearchSortControl from "./search/SearchSortControl";

afterEach(cleanup);

describe("SortControl direction arrow (DK-LIB-A)", () => {
  it("draws an arrow icon button for every sort key and flips the direction", () => {
    for (const sort of ["recent", "indexed", "created", "title", "words"] as const) {
      const onSort = vi.fn();
      const c = render(<SortControl sort={sort} dir="desc" onSort={onSort} />);
      const btn = c.container.querySelector<HTMLButtonElement>(".sort-control__dir")!;
      expect(btn.querySelector("svg")).not.toBeNull();
      expect(btn.textContent).toBe("");
      expect(btn.getAttribute("aria-label")).toBe("descending");
      fireEvent.click(btn);
      expect(onSort).toHaveBeenCalledWith(sort, "asc");
      c.unmount();
    }
  });

  it("an ascending sort offers the way back", () => {
    const onSort = vi.fn();
    const c = render(<SortControl sort="title" dir="asc" onSort={onSort} />);
    const btn = c.container.querySelector<HTMLButtonElement>(".sort-control__dir")!;
    expect(btn.getAttribute("aria-label")).toBe("ascending");
    fireEvent.click(btn);
    expect(onSort).toHaveBeenCalledWith("title", "desc");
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
