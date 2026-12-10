// @vitest-environment jsdom
//
// PH2-BAR - on a phone the as-of strip is ONE row (caption + chevron) that
// opens a slim sheet holding the two exits. The desktop render is pinned by
// AsOfBar.test.tsx (renderToString, no phone switch).
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { AsOfBarView } from "./AsOfBar";
import { resolveMemento } from "../../lib/memento";
import type { Version } from "../../api/versions";

vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => true }));

afterEach(cleanup);

const v = (ref: string, source: Version["source"], ts_unix: number): Version => ({
  ref,
  source,
  label: "",
  author: "",
  ts_unix,
  short: ref,
});
const timeline = [v("WORKING", "working", 300), v("index:2", "index", 200)];

describe("AsOfBarView on a phone", () => {
  it("is one row carrying the caption, with the exits behind a tap", () => {
    const { container } = render(
      <AsOfBarView memento={resolveMemento(timeline, 250)} loading={false} onToday={() => {}} />,
    );
    const bar = container.querySelector('[data-testid="asof-bar"]')!;
    expect(bar.classList.contains("asof-bar--phone")).toBe(true);
    expect(bar.querySelector('[data-testid="asof-caption"]')!.textContent).toContain(
      "nearest earlier version",
    );
    expect(container.querySelector('[data-testid="asof-today"]')).toBeNull();
    fireEvent.click(bar.querySelector(".asof-bar__row")!);
    expect(container.querySelector("[data-kb-sheet]")).not.toBeNull();
    expect(container.querySelector('[data-testid="asof-today"]')!.textContent).toContain(
      "back to today",
    );
  });

  it("back to today fires and closes the sheet", () => {
    const onToday = vi.fn();
    const { container } = render(
      <AsOfBarView memento={resolveMemento(timeline, 250)} loading={false} onToday={onToday} />,
    );
    fireEvent.click(container.querySelector(".asof-bar__row")!);
    fireEvent.click(container.querySelector('[data-testid="asof-today"]')!);
    expect(onToday).toHaveBeenCalledTimes(1);
    expect(container.querySelector("[data-kb-sheet]")).toBeNull();
  });

  it("then | now appears only with a split handler, and flips to close split", () => {
    const onSplit = vi.fn();
    const none = render(
      <AsOfBarView memento={resolveMemento(timeline, 250)} loading={false} onToday={() => {}} />,
    );
    fireEvent.click(none.container.querySelector(".asof-bar__row")!);
    expect(none.container.querySelector('[data-testid="asof-split"]')).toBeNull();
    cleanup();
    const open = render(
      <AsOfBarView memento={resolveMemento(timeline, 250)} loading={false} split="open" onSplit={onSplit} onToday={() => {}} />,
    );
    fireEvent.click(open.container.querySelector(".asof-bar__row")!);
    const split = open.container.querySelector('[data-testid="asof-split"]')!;
    expect(split.textContent).toContain("then | now");
    fireEvent.click(split);
    expect(onSplit).toHaveBeenCalledTimes(1);
    cleanup();
    const close = render(
      <AsOfBarView memento={resolveMemento(timeline, 250)} loading={false} split="close" onSplit={onSplit} onToday={() => {}} />,
    );
    fireEvent.click(close.container.querySelector(".asof-bar__row")!);
    expect(close.container.querySelector('[data-testid="asof-split"]')!.textContent).toContain(
      "close split",
    );
  });
});
