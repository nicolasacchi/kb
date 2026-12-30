// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import SearchChipBar from "./SearchChipBar";

afterEach(cleanup);

describe("SearchChipBar", () => {
  it("one press takes one filter away, or all of them", () => {
    const [one, two, all] = [vi.fn(), vi.fn(), vi.fn()];
    render(
      <SearchChipBar
        chips={[
          { key: "a", label: "Tag: pm", onRemove: one },
          { key: "b", label: "Contains code", onRemove: two },
        ]}
        onClearAll={all}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Remove filter: Tag: pm" }));
    expect([one, two, all].map((f) => f.mock.calls.length)).toEqual([1, 0, 0]);
    fireEvent.click(screen.getByRole("button", { name: "Clear filter" }));
    expect(all).toHaveBeenCalledTimes(1);
  });

  it("without a filter there is no row at all", () => {
    const { container } = render(<SearchChipBar chips={[]} onClearAll={() => {}} />);
    expect(container.innerHTML).toBe("");
  });
});
