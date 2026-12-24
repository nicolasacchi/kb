// @vitest-environment jsdom
// PHONEMIN: the phone find bar counts, steps (wrapping), marks the match, closes on the button, Escape
// and the platform close request, and never sends a byte.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

const closeReq = vi.hoisted(() => ({ active: false, onClose: (() => {}) as () => void }));
vi.mock("@kb/ui/useCloseRequest", () => ({
  useCloseRequest: (active: boolean, onClose: () => void) => {
    closeReq.active = active;
    closeReq.onClose = onClose;
  },
}));

import { PhoneFindBar, type FindTerm } from "./PhoneFindBar";
import { findNote, hitIndex } from "./phoneFind";
import { FIND_START } from "../find";

const LINES = ["alpha beta", "no match here", "beta and beta", "tail"];

function fake(over: Partial<FindTerm["buffer"]["active"]> = {}) {
  const calls = { select: vi.fn(), scroll: vi.fn(), clear: vi.fn() };
  const term: FindTerm = {
    rows: 2,
    buffer: {
      active: { length: LINES.length, baseY: 2, viewportY: 0, getLine: (y) => (LINES[y] === undefined ? undefined : { translateToString: () => LINES[y] }), ...over },
    },
    scrollLines: calls.scroll,
    select: calls.select,
    clearSelection: calls.clear,
  };
  return { term, calls };
}

const type = (v: string) => fireEvent.change(screen.getByTestId("kb-term-phone-find-input"), { target: { value: v } });
const note = () => screen.getByTestId("kb-term-phone-find-note").textContent;

beforeEach(() => {
  closeReq.active = false;
});
afterEach(cleanup);

describe("phoneFind helpers", () => {
  const src = { length: LINES.length, lineToString: (y: number) => LINES[y] ?? "" };
  it("hitIndex is the 1-based reading-order position; findNote is the count or i/n", () => {
    expect(hitIndex(src, "beta", { line: 0, col: 6, length: 4 })).toBe(1);
    expect(hitIndex(src, "beta", { line: 2, col: 9, length: 4 })).toBe(3);
    expect(hitIndex(src, "beta", { line: 3, col: 0, length: 4 })).toBe(0);
    expect(findNote(src, "beta", null)).toBe("3 matches");
    expect(findNote(src, "tail", null)).toBe("1 match");
    expect(findNote(src, "zzz", null)).toBe("0 matches");
    expect(findNote(src, "", null)).toBe("");
    expect(findNote(src, "beta", { line: 2, col: 9, length: 4 })).toBe("3/3");
    expect(FIND_START.col).toBe(-1);
  });
});

describe("PhoneFindBar", () => {
  it("focuses its field on open and shows the match count while typing", () => {
    const { term } = fake();
    render(<PhoneFindBar term={term} onClose={() => {}} />);
    expect(document.activeElement).toBe(screen.getByTestId("kb-term-phone-find-input"));
    type("beta");
    expect(note()).toBe("3 matches");
    type("nothing");
    expect(note()).toBe("0 matches");
    type("");
    expect(note()).toBe("");
  });

  it("Next steps through every match in order and wraps; Prev goes back and wraps; each is selected", () => {
    const { term, calls } = fake();
    render(<PhoneFindBar term={term} onClose={() => {}} />);
    type("beta");
    const next = () => fireEvent.click(screen.getByTestId("kb-term-phone-find-next"));
    next();
    expect(note()).toBe("1/3");
    expect(calls.select).toHaveBeenLastCalledWith(6, 0, 4);
    next();
    expect(note()).toBe("2/3");
    expect(calls.select).toHaveBeenLastCalledWith(0, 2, 4);
    next();
    expect(note()).toBe("3/3");
    next();
    expect(note()).toBe("1/3");
    fireEvent.click(screen.getByTestId("kb-term-phone-find-prev"));
    expect(note()).toBe("3/3");
    expect(calls.select).toHaveBeenLastCalledWith(9, 2, 4);
  });

  it("Enter is Next and Shift+Enter is Prev", () => {
    const { term } = fake();
    render(<PhoneFindBar term={term} onClose={() => {}} />);
    type("beta");
    const input = screen.getByTestId("kb-term-phone-find-input");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(note()).toBe("1/3");
    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
    expect(note()).toBe("3/3");
  });

  it("scrolls only when the match is outside the visible rows, centring it within the scrollback", () => {
    const { term, calls } = fake({ viewportY: 0 });
    render(<PhoneFindBar term={term} onClose={() => {}} />);
    type("tail");
    fireEvent.click(screen.getByTestId("kb-term-phone-find-next"));
    // line 3, rows 2: target = min(max(3 - 1, 0), baseY 2) = 2, from viewportY 0.
    expect(calls.scroll).toHaveBeenCalledWith(2);
    cleanup();
    const visible = fake({ viewportY: 0 });
    render(<PhoneFindBar term={visible.term} onClose={() => {}} />);
    type("alpha");
    fireEvent.click(screen.getByTestId("kb-term-phone-find-next"));
    expect(visible.calls.scroll).not.toHaveBeenCalled();
  });

  it("a query with no match says 0 matches and selects nothing", () => {
    const { term, calls } = fake();
    render(<PhoneFindBar term={term} onClose={() => {}} />);
    type("zzz");
    fireEvent.click(screen.getByTestId("kb-term-phone-find-next"));
    expect(note()).toBe("0 matches");
    expect(calls.select).not.toHaveBeenCalled();
  });

  it("Close, Escape and the platform close request each close it, clear the selection and restore focus", () => {
    for (const how of ["button", "escape", "request"] as const) {
      const { term, calls } = fake();
      const onClose = vi.fn();
      const restore = vi.fn();
      const { unmount } = render(<PhoneFindBar term={term} onClose={onClose} restoreFocus={restore} />);
      expect(closeReq.active).toBe(true);
      if (how === "button") fireEvent.click(screen.getByTestId("kb-term-phone-find-close"));
      else if (how === "escape") fireEvent.keyDown(screen.getByTestId("kb-term-phone-find-input"), { key: "Escape" });
      else closeReq.onClose();
      expect(onClose, how).toHaveBeenCalledTimes(1);
      expect(restore, how).toHaveBeenCalledTimes(1);
      expect(calls.clear, how).toHaveBeenCalled();
      unmount();
    }
  });

  it("unmounting from outside (Read mode, another terminal) clears the selection", () => {
    const { term, calls } = fake();
    const { unmount } = render(<PhoneFindBar term={term} onClose={() => {}} />);
    type("beta");
    fireEvent.click(screen.getByTestId("kb-term-phone-find-next"));
    expect(calls.select).toHaveBeenCalled();
    calls.clear.mockClear();
    unmount();
    expect(calls.clear).toHaveBeenCalledTimes(1);
  });

  it("every control is a button or the field; there is no way to send input from it", () => {
    const { term } = fake();
    render(<PhoneFindBar term={term} onClose={() => {}} />);
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("data-testid"))).toEqual([
      "kb-term-phone-find-prev",
      "kb-term-phone-find-next",
      "kb-term-phone-find-close",
    ]);
  });

  it("moving focus out of the bar clears the match selection; focus inside the bar does not", () => {
    const { term, calls } = fake();
    const outside = document.createElement("textarea");
    document.body.appendChild(outside);
    render(<PhoneFindBar term={term} onClose={() => {}} />);
    type("beta");
    fireEvent.click(screen.getByTestId("kb-term-phone-find-next"));
    expect(calls.select).toHaveBeenCalledTimes(1);
    calls.clear.mockClear();
    // Prev, Next and the field themselves never clear it.
    for (const id of ["kb-term-phone-find-prev", "kb-term-phone-find-next", "kb-term-phone-find-input"]) {
      act(() => screen.getByTestId(id).focus());
    }
    expect(calls.clear).not.toHaveBeenCalled();
    // The direct-typing proxy (or the terminal) taking focus does.
    act(() => outside.focus());
    expect(calls.clear).toHaveBeenCalledTimes(1);
    outside.remove();
  });

  it("over a short history it asks for the rest and says what it searched; then it counts again, on the same match", () => {
    let lines = ["beta one", "tail"];
    let type_ = "normal";
    const select = vi.fn();
    const term: FindTerm = {
      rows: 10,
      buffer: {
        get active() {
          return {
            type: type_,
            length: lines.length,
            baseY: 0,
            viewportY: 0,
            getLine: (y: number) => {
              const text = lines[y];
              return text === undefined ? undefined : { translateToString: () => text };
            },
          };
        },
      },
      scrollLines: () => {},
      select,
    };
    const need = vi.fn();
    const bar = (history: "whole" | "short" | "loading") => <PhoneFindBar term={term} history={history} onNeedHistory={need} onClose={() => {}} />;
    const { rerender, unmount } = render(bar("short"));
    expect(need).toHaveBeenCalled();
    type("beta");
    expect(note()).toBe("1+ match in the last 2,000 lines only");
    rerender(bar("loading"));
    expect(note()).toBe("1+ match in the last 2,000 lines, loading the rest");
    fireEvent.click(screen.getByTestId("kb-term-phone-find-next"));
    expect(select).toHaveBeenLastCalledWith(0, 0, 4);
    lines = ["old beta", ...lines];
    rerender(bar("whole"));
    expect(note()).toBe("2/2");
    expect(select).toHaveBeenLastCalledWith(0, 1, 4);
    unmount();

    // A full-screen program's screen has no history: nothing is missing from it.
    type_ = "alternate";
    need.mockClear();
    render(bar("short"));
    type("beta");
    expect(note()).toBe("2 matches");
    expect(need).not.toHaveBeenCalled();
  });

  it("stops listening once the bar unmounts", () => {
    const { term, calls } = fake();
    const outside = document.createElement("textarea");
    document.body.appendChild(outside);
    const { unmount } = render(<PhoneFindBar term={term} onClose={() => {}} />);
    unmount();
    calls.clear.mockClear();
    act(() => outside.focus());
    expect(calls.clear).not.toHaveBeenCalled();
    outside.remove();
  });
});
