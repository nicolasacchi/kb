// @vitest-environment jsdom
// CVFIND - the list's additive reading of the find highlight: the ACTIVE hit's line is
// shown open (that hit only), its text is marked, and a `:raw` key opens the bounded raw
// result with marks. No active hit means the list renders exactly as before.

import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { createRef, type ReactElement, type Ref } from "react";
import type { Turn } from "../../api/generated/Turn";
import { ConvHighlightContext, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvViewList, type ConvListHandle } from "./ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns } from "./convKinds";
import { EMPTY_CTX } from "./convLinks";
import { mkTurn } from "./convTurnsFixture.testutil";

const tool = (headline: string, preview: string, raw: string) =>
  ({
    item: "ToolCall",
    name: "Bash",
    kind: "other",
    headline,
    input_view: { kind: "Small", pretty: "" },
    result: { preview, is_error: false, raw },
    unpaired: false,
    path_for_link: null,
  }) as const;

const human = mkTurn(0, { items: [{ item: "Prose", text: "hello there" }] });
const assistant: Turn = mkTurn(1, {
  role: "assistant",
  items: [tool("quokka build", "ok", "log quokka end"), tool("second tool", "fine", "nothing here")],
});
const KEY0 = `${assistant.id}:0`;

function list(hl: ConvHighlight, turns: Turn[] = [human, assistant], ref?: Ref<ConvListHandle>): ReactElement {
  const g = groupTurns(turns);
  return (
    <ConvHighlightContext.Provider value={hl}>
      <ConvViewList
        ref={ref}
        blocks={g.blocks}
        hiddenSubagent={0}
        visibleCount={turns.length}
        total={turns.length}
        canLoadOlder={false}
        loadingOlder={false}
        onLoadOlder={() => undefined}
        states={DEFAULT_KIND_STATES}
        linkCtx={EMPTY_CTX}
        presumed={false}
        place={null}
        onPlace={() => undefined}
        onAtEnd={() => undefined}
      />
    </ConvHighlightContext.Provider>
  );
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("jumping to a find hit", () => {
  const LIST_TOP = 100;
  const LIST_H = 400;
  const A = mkTurn(0, { items: [{ item: "Prose", text: "the quokka of the previous hit" }] });
  const B = mkTurn(2, { items: [{ item: "Prose", text: "the quokka that is jumped to" }] });
  const on = (t: Turn): ConvHighlight => ({ query: "quokka", activeKey: `${t.id}:0` });

  const frames = async (n: number): Promise<void> => {
    for (let i = 0; i < n; i += 1) await new Promise((r) => window.requestAnimationFrame(r));
  };

  /** The list with a stubbed layout: `at` is where each turn, and the mark in it, stands in the list's content. */
  async function mount(first: ConvHighlight) {
    const at: Record<string, number> = { [A.id]: 2000, [B.id]: 404 };
    const handle = createRef<ConvListHandle>();
    const { container, rerender } = render(list(first, [A, B], handle));
    // The list's own opening scroll takes a frame more.
    await frames(2);
    const el = container.querySelector<HTMLElement>('[data-testid="convview-scroll"]')!;
    let top = 0;
    Object.defineProperty(el, "clientHeight", { value: LIST_H });
    Object.defineProperty(el, "scrollTop", { get: () => top, set: (v: number) => (top = v) });
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element): DOMRect {
      const block = this.closest<HTMLElement>("[data-block]")?.dataset.block ?? "";
      const [y, height] = this === el ? [LIST_TOP, LIST_H] : [LIST_TOP + (at[block] ?? 0) - top, 20];
      return { x: 0, y, top: y, bottom: y + height, left: 0, right: 300, width: 300, height, toJSON: () => ({}) };
    });
    return { at, el, handle: handle.current!, show: (hl: ConvHighlight) => rerender(list(hl, [A, B], handle)) };
  }

  it("keeps the mark in place when its row moves after the first scroll", async () => {
    const { at, el, handle } = await mount(on(B));
    expect(handle.jumpTo(B.id, true)).toBe(true);
    expect(el.scrollTop).toBe(404 - LIST_H / 4);
    // The rows above are measured now, and shorter than estimated.
    at[B.id] = 269;
    await waitFor(() => expect(el.scrollTop).toBe(269 - LIST_H / 4));
  });

  it("does not follow the previous hit's mark while that one is still active", async () => {
    const { el, handle, show } = await mount(on(A));
    handle.jumpTo(B.id, true);
    await frames(3);
    expect(el.scrollTop, "the block that was jumped to").toBe(404);
    show(on(B));
    await waitFor(() => expect(el.scrollTop).toBe(404 - LIST_H / 4));
  });

  it.each<[string, (el: HTMLElement, handle: ConvListHandle) => void]>([
    ["a wheel", (el) => fireEvent.wheel(el)],
    ["a finger that was already down", (el) => fireEvent.touchMove(el)],
    ["a wheel over the terminal strip", (_el, handle) => handle.scrollByPx(50)],
    ["the Latest button", (_el, handle) => handle.scrollToEnd()],
  ])("%s ends the hold", async (_name, input) => {
    const { el, handle } = await mount(on(B));
    handle.jumpTo(B.id, true);
    input(el, handle);
    await frames(2);
    el.scrollTop = 900;
    await frames(3);
    expect(el.scrollTop).toBe(900);
  });
});

describe("ConvViewList with a find highlight", () => {
  it("shows the active hit's folded line open and marked, and leaves its sibling folded", () => {
    const { container } = render(list({ query: "quokka", activeKey: KEY0 }));
    // Tools are folded by default: only the second call stays a fold line (the hit splits the work
    // run, and what is left of it is a run of one, which is never grouped).
    expect(container.querySelector('[data-testid="convview-work"]')).toBeNull();
    expect(container.querySelectorAll('[data-testid="convview-fold"]')).toHaveLength(1);
    expect(container.querySelector('[data-testid="convview-fold"]')?.textContent).toContain("second tool");
    const active = container.querySelector('mark[data-active="true"]');
    expect(active?.textContent).toBe("quokka");
    expect(active?.closest('[data-testid="convview-item"]')?.textContent).toContain("quokka build");
  });

  it("marks a multi-word query that matches across a newline in the raw result", () => {
    const t: Turn = mkTurn(2, {
      role: "assistant",
      items: [tool("split build", "ok", "alpha\n  beta gamma")],
    });
    const g = groupTurns([human, t]);
    const { container } = render(
      <ConvHighlightContext.Provider value={{ query: "alpha beta", activeKey: `${t.id}:0:raw` }}>
        <ConvViewList
          blocks={g.blocks}
          hiddenSubagent={0}
          visibleCount={2}
          total={2}
          canLoadOlder={false}
          loadingOlder={false}
          onLoadOlder={() => undefined}
          states={DEFAULT_KIND_STATES}
          linkCtx={EMPTY_CTX}
          presumed={false}
          place={null}
          onPlace={() => undefined}
          onAtEnd={() => undefined}
        />
      </ConvHighlightContext.Provider>,
    );
    const mark = container.querySelector('[data-testid="convview-raw"] mark[data-active="true"]');
    expect(mark?.textContent).toBe("alpha\n  beta");
  });

  it("a :raw key opens the raw result and marks the query in it", () => {
    const { container } = render(list({ query: "quokka", activeKey: `${KEY0}:raw` }));
    const raw = container.querySelector('[data-testid="convview-raw"]');
    expect(raw).not.toBeNull();
    const mark = raw?.querySelector('mark[data-active="true"]');
    expect(mark?.textContent).toBe("quokka");
    expect(raw?.textContent).toBe("log quokka end");
    // The second call's raw result is not opened.
    expect(container.querySelectorAll('[data-testid="convview-raw"]')).toHaveLength(1);
  });

  it("no active hit, or one that matches nothing here, renders byte-identical to no highlight", () => {
    const base = render(list(NO_HIGHLIGHT)).container.innerHTML;
    cleanup();
    // CVRICH1: the default view folds the two calls under one Worked row.
    expect(base).toContain('data-testid="convview-work"');
    expect(base).not.toContain('data-testid="convview-fold"');
    for (const hl of [
      { query: "quokka", activeKey: null },
      { query: "quokka", activeKey: "t-000000000099:0" },
      { query: "quokka", activeKey: `${assistant.id}:10` },
    ]) {
      const { container } = render(list(hl));
      expect(container.innerHTML).toBe(base);
      expect(container.querySelectorAll('[data-testid="convview-work"]')).toHaveLength(1);
      expect(container.querySelector('[data-testid="convview-work"]')?.textContent).toBe("Worked 2 steps 2 tool calls");
      cleanup();
    }
  });
});
