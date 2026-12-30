// @vitest-environment jsdom
// The field of the page Search: what is typed goes to the address after a short pause, a deliberate act at once.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import SearchInput, { SEARCH_FIELD } from "./SearchInput";

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const field = () => screen.getByRole("searchbox", { name: SEARCH_FIELD }) as HTMLInputElement;
const clear = () => screen.queryByRole("button", { name: "Clear the search" });

describe("SearchInput", () => {
  it("says what it searches", () => {
    render(<SearchInput value="" onChange={() => {}} />);
    expect(field().placeholder).toBe("Search documents, conversations and memories");
  });

  it("the X is there only with text, and empties the field and the address at once", () => {
    const onChange = vi.fn();
    render(<SearchInput value="canon" onChange={onChange} />);
    fireEvent.click(clear()!);
    expect(onChange).toHaveBeenCalledWith("");
    expect(field().value).toBe("");
    expect(document.activeElement).toBe(field());
    expect(clear()).toBeNull();
    fireEvent.change(field(), { target: { value: "a" } });
    expect(clear()).not.toBeNull();
  });

  it("typing waits for a pause; Enter does not, and says the words are final", () => {
    const [onChange, onEnter] = [vi.fn(), vi.fn()];
    render(<SearchInput value="" onChange={onChange} onEnter={onEnter} />);
    fireEvent.change(field(), { target: { value: "tabs" } });
    expect(onChange).not.toHaveBeenCalled();
    act(() => void vi.advanceTimersByTime(200));
    expect(onChange).toHaveBeenCalledWith("tabs");
    expect(onEnter).not.toHaveBeenCalled();
    fireEvent.change(field(), { target: { value: "tabs again" } });
    fireEvent.submit(field().form!);
    expect(onEnter).toHaveBeenCalledWith("tabs again");
    expect(onChange).toHaveBeenLastCalledWith("tabs again");
  });

  it("takes the focus when it appears, but not from an open menu", () => {
    const { unmount } = render(<SearchInput value="" onChange={() => {}} />);
    expect(document.activeElement).toBe(field());
    unmount();
    render(<button data-kb-menu-item="">canon</button>);
    const item = screen.getByRole("button", { name: "canon" });
    item.focus();
    render(<SearchInput value="" onChange={() => {}} />);
    expect(document.activeElement).toBe(item);
  });

  it("does not take the focus from the open corpus menu, whose keyboard is in a field", () => {
    render(
      <div className="kb-picker">
        <input aria-label="Find a corpus" />
      </div>,
    );
    const find = screen.getByRole("textbox", { name: "Find a corpus" });
    find.focus();
    render(<SearchInput value="" onChange={() => {}} />);
    expect(document.activeElement).toBe(find);
  });

  it("on a phone it does not raise the keyboard over results, and lowers it when the search starts", () => {
    render(<SearchInput value="canon" onChange={() => {}} phone />);
    expect(document.activeElement).not.toBe(field());
    field().focus();
    fireEvent.submit(field().form!);
    expect(document.activeElement).not.toBe(field());
  });

  it("arrow down goes on to the results", () => {
    const onDown = vi.fn();
    render(<SearchInput value="canon" onChange={() => {}} onDown={onDown} />);
    fireEvent.keyDown(field(), { key: "ArrowDown" });
    expect(onDown).toHaveBeenCalledTimes(1);
  });
});
