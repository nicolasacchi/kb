// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useRovingCursor } from "./useRovingCursor";

const activate = vi.fn();
function List() {
  const { focusedIndex } = useRovingCursor({ rows: 5, onActivate: activate, scrollToIndex: () => {} });
  return (
    <>
      <output data-testid="at">{focusedIndex}</output>
      <button>filter</button>
      {[0, 1, 2, 3, 4].map((i) => (
        <div key={i} data-kb-index={i}>
          <a href={`#${i}`}>item {i}</a>
        </div>
      ))}
    </>
  );
}
const at = () => screen.getByTestId("at").textContent;

afterEach(() => {
  cleanup();
  activate.mockReset();
});

describe("useRovingCursor and the keyboard focus", () => {
  it("goes on from the item that holds the focus", () => {
    render(<List />);
    screen.getByText("item 2").focus();
    fireEvent.keyDown(screen.getByText("item 2"), { key: "ArrowDown" });
    expect(at()).toBe("3");
  });

  it("leaves Enter to the button that has the focus", () => {
    render(<List />);
    fireEvent.keyDown(document.body, { key: "ArrowDown" });
    expect(at()).toBe("0");
    fireEvent.keyDown(screen.getByText("filter"), { key: "Enter" });
    expect(activate).not.toHaveBeenCalled();
    fireEvent.keyDown(document.body, { key: "Enter" });
    expect(activate).toHaveBeenCalledWith(0);
  });
});
