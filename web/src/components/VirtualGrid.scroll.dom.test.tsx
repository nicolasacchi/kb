// @vitest-environment jsdom
// The Library scrolls with the page, in the shell's `.view`. The grid must draw what the reader scrolls to and ask for
// the next page near its end: listening to the window, it drew the first rows and nothing else.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { DocSummary } from "../api/client";
import VirtualGrid, { DESKTOP_ROW_STRIDE } from "./VirtualGrid";

vi.mock("./Card", () => ({
  default: ({ doc, tabStop }: { doc: DocSummary; tabStop: boolean }) => (
    <a href={`/a/docs/${doc.id}`} data-stop={tabStop}>
      {doc.title}
    </a>
  ),
}));

const docs = Array.from({ length: 100 }, (_, i) => ({
  id: `d${i}`,
  title: `Doc ${i}`,
  source_relative: `d${i}.html`,
})) as unknown as DocSummary[];

const ui = (focusedIndex: number, onEnd = vi.fn()) => (
  <main id="main">
    <section className="view">
      <VirtualGrid docs={docs} kb="docs" progress={new Map()} hasMore onEnd={onEnd} focusedIndex={focusedIndex} />
    </section>
  </main>
);
const scrollTo = (y: number) => {
  const view = document.querySelector<HTMLElement>(".view")!;
  view.scrollTop = y;
  fireEvent.scroll(view);
};
const stops = () => [...document.querySelectorAll('[data-stop="true"]')].map((a) => a.textContent);

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  // jsdom lays nothing out: the scroller is 800 px tall, one column wide.
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(800);
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(300);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("VirtualGrid in the page's scroller", () => {
  it("draws the rows the page is scrolled to, and lets go of the first ones", () => {
    render(ui(-1));
    expect(screen.queryByText("Doc 0")).not.toBeNull();
    expect(screen.queryByText("Doc 40")).toBeNull();
    scrollTo(40 * DESKTOP_ROW_STRIDE);
    expect(screen.queryByText("Doc 40")).not.toBeNull();
    expect(screen.queryByText("Doc 0")).toBeNull();
  });

  it("asks for the next page near the end, not before", () => {
    const onEnd = vi.fn();
    render(ui(-1, onEnd));
    expect(onEnd).not.toHaveBeenCalled();
    scrollTo(98 * DESKTOP_ROW_STRIDE);
    expect(onEnd).toHaveBeenCalled();
  });

  it("is one tab stop: the first card in sight, or the cursor's", () => {
    const r = render(ui(-1));
    expect(stops()).toEqual(["Doc 0"]);
    scrollTo(40 * DESKTOP_ROW_STRIDE);
    expect(stops()).toEqual(["Doc 40"]);
    r.rerender(ui(42));
    expect(stops()).toEqual(["Doc 42"]);
  });

  it("takes the keyboard focus along with the cursor only when it is in the grid", () => {
    const r = render(ui(0));
    r.rerender(ui(1));
    expect(document.activeElement).toBe(document.body);
    screen.getByText("Doc 1").focus();
    r.rerender(ui(2));
    expect(document.activeElement).toBe(screen.getByText("Doc 2"));
  });
});
