// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LOADING_ROWS_DELAY_MS, LoadingRows } from "./LoadingRows";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  vi.useRealTimers();
});
function mount(node: ReactElement): HTMLElement {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(node));
  return host.querySelector<HTMLElement>('[role="status"]')!;
}

describe("LoadingRows", () => {
  it("keeps the final room from the first frame, without a word", () => {
    const el = mount(<LoadingRows rows={4} rowHeight="44px" label="Loading sessions" />);
    const rows = [...el.querySelectorAll<HTMLElement>(".kb-loadrows__row")];
    expect(rows.map((r) => r.style.height)).toEqual(["44px", "44px", "44px", "44px"]);
    expect(el.textContent).toBe("");
    expect(el.dataset.shown).toBe("false");
  });

  it("speaks and shows only after the wait, and the room does not change", () => {
    const el = mount(<LoadingRows rows={2} label="Loading sessions" />);
    act(() => void vi.advanceTimersByTime(LOADING_ROWS_DELAY_MS - 1));
    expect(el.textContent).toBe("");
    act(() => void vi.advanceTimersByTime(1));
    expect(el.textContent).toBe("Loading sessions");
    expect(el.dataset.shown).toBe("true");
    expect(el.querySelectorAll(".kb-loadrows__row")).toHaveLength(2);
  });

  it("only the words are read out: every row is hidden from assistive tech", () => {
    const el = mount(<LoadingRows rows={3} />);
    for (const r of el.querySelectorAll(".kb-loadrows__row")) expect(r.getAttribute("aria-hidden")).toBe("true");
  });

  it("a list that arrives first leaves no timer behind", () => {
    mount(<LoadingRows />);
    act(() => root!.render(<ul />));
    expect(vi.getTimerCount()).toBe(0);
  });
});
