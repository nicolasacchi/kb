// @vitest-environment jsdom
// The Library scrolls with the page, in the shell's `.view`. The grid must draw what the reader scrolls to and ask for
// the next page near its end: listening to the window, it drew the first rows and nothing else.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { DocSummary } from "../api/client";
import VirtualGrid, { DESKTOP_ROW_STRIDE } from "./VirtualGrid";

vi.mock("./Card", () => ({
  default: ({ doc }: { doc: DocSummary }) => (
    <a href={`/a/docs/${doc.id}`}>
      {doc.title}
    </a>
  ),
}));

const docs = Array.from({ length: 100 }, (_, i) => ({
  id: `d${i}`,
  title: `Doc ${i}`,
  source_relative: `d${i}.html`,
})) as unknown as DocSummary[];

const ui = (onEnd = vi.fn()) => (
  <main id="main">
    <section className="view">
      <VirtualGrid docs={docs} kb="docs" progress={new Map()} hasMore onEnd={onEnd} focusedIndex={-1} />
    </section>
  </main>
);
const scrollTo = (y: number) => {
  const view = document.querySelector<HTMLElement>(".view")!;
  view.scrollTop = y;
  fireEvent.scroll(view);
};

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  // jsdom lays nothing out: the scroller is 800 px tall, one column wide.
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(800);
  vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(300);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("VirtualGrid in the page's scroller", () => {
  it("draws the rows the page is scrolled to, and lets go of the first ones", () => {
    render(ui());
    expect(screen.queryByText("Doc 0")).not.toBeNull();
    expect(screen.queryByText("Doc 40")).toBeNull();
    scrollTo(40 * DESKTOP_ROW_STRIDE);
    expect(screen.queryByText("Doc 40")).not.toBeNull();
    expect(screen.queryByText("Doc 0")).toBeNull();
  });

  it("asks for the next page near the end, not before", () => {
    const onEnd = vi.fn();
    render(ui(onEnd));
    expect(onEnd).not.toHaveBeenCalled();
    scrollTo(98 * DESKTOP_ROW_STRIDE);
    expect(onEnd).toHaveBeenCalled();
  });
});
