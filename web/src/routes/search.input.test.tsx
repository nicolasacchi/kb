// @vitest-environment jsdom
//
// DKLIBB - the query field: a leading icon and a clear X that shows only while the field has text and
// empties the query at once (no debounce). The phone keeps its markup (no leading icon, no clear button).
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { SearchInput } from "./search";

vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => false }));

afterEach(cleanup);

describe("SearchInput on a desktop", () => {
  it("shows the clear X only while there is text; clicking it writes an empty query immediately and refocuses", () => {
    const onChange = vi.fn();
    const { container } = render(<SearchInput value="canon" onChange={onChange} phone={false} />);
    expect(container.querySelector(".kb-search__box > svg")).not.toBeNull();
    const clear = screen.getByRole("button", { name: "clear search" });
    fireEvent.click(clear);
    expect(onChange).toHaveBeenCalledWith("");
    const input = screen.getByRole("searchbox", { name: "search query" }) as HTMLInputElement;
    expect(input.value).toBe("");
    expect(document.activeElement).toBe(input);
    expect(screen.queryByRole("button", { name: "clear search" })).toBeNull();
  });

  it("has no clear X when the field is empty, and typing brings it in", () => {
    render(<SearchInput value="" onChange={() => {}} phone={false} />);
    expect(screen.queryByRole("button", { name: "clear search" })).toBeNull();
    fireEvent.change(screen.getByRole("searchbox", { name: "search query" }), { target: { value: "a" } });
    expect(screen.getByRole("button", { name: "clear search" })).toBeTruthy();
  });

  it("takes the focus when it appears, but not from an open menu", () => {
    const { unmount } = render(<SearchInput value="" onChange={() => {}} phone={false} />);
    expect(document.activeElement).toBe(screen.getByRole("searchbox", { name: "search query" }));
    unmount();
    render(<button data-kb-menu-item="">canon</button>);
    const item = screen.getByRole("button", { name: "canon" });
    item.focus();
    render(<SearchInput value="" onChange={() => {}} phone={false} />);
    expect(document.activeElement).toBe(item);
  });

  it("does not take the focus from the open corpus menu, whose keyboard is in a field", () => {
    render(
      <div className="kb-picker">
        <input aria-label="Find a corpus" />
      </div>,
    );
    const field = screen.getByRole("textbox", { name: "Find a corpus" });
    field.focus();
    render(<SearchInput value="" onChange={() => {}} phone={false} />);
    expect(document.activeElement).toBe(field);
  });

  it("a phone renders neither the leading icon nor the clear X", () => {
    const { container } = render(<SearchInput value="canon" onChange={() => {}} phone />);
    expect(container.querySelector(".kb-search__box > svg")).toBeNull();
    expect(screen.queryByRole("button", { name: "clear search" })).toBeNull();
  });
});
