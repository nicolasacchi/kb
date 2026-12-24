// @vitest-environment jsdom
// CVPERF - what the list does (and does not do) to open fast: older turns load when a scroll
// leaves the top, the reading block holds its place across the prepend, folded bodies are not in
// the DOM, and a capture that changes one turn re-renders only that turn. Layout is stubbed
// (jsdom has none): the scroller is 500px tall and each block is 200px, shared by its turns. The
// windowed list has its own file (ConvViewList.window.dom.test.tsx).

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import type { ReactElement } from "react";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { ConvViewList, convRenderProbe } from "./ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns, type KindStates } from "./convKinds";
import { EMPTY_CTX, type LinkCtx } from "./convLinks";
import { mkTurn } from "./convTurnsFixture.testutil";

const CLIENT_H = 500;
const BLOCK_H = 200;
const CAPTION_H = 50;
const SCROLL_H = 5000;

// ----------------------------------------------------------------- layout stub

const scrollTops = new WeakMap<Element, number>();
const isScroller = (e: Element): boolean => e.getAttribute("data-testid") === "convview-scroll";
const protoRect = Element.prototype.getBoundingClientRect;
const descs = {
  clientHeight: Object.getOwnPropertyDescriptor(Element.prototype, "clientHeight"),
  scrollHeight: Object.getOwnPropertyDescriptor(Element.prototype, "scrollHeight"),
  scrollTop: Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop"),
};

function installLayout(): void {
  const def = (name: "clientHeight" | "scrollHeight" | "scrollTop", get: (e: Element) => number, set?: (e: Element, v: number) => void) => {
    const orig = descs[name];
    Object.defineProperty(Element.prototype, name, {
      configurable: true,
      get(this: Element) {
        return isScroller(this) ? get(this) : (orig?.get?.call(this) ?? 0);
      },
      set(this: Element, v: number) {
        if (isScroller(this) && set) set(this, v);
        else orig?.set?.call(this, v);
      },
    });
  };
  def("clientHeight", () => CLIENT_H);
  def("scrollHeight", () => SCROLL_H);
  def(
    "scrollTop",
    (e) => scrollTops.get(e) ?? 0,
    (e, v) => scrollTops.set(e, v),
  );
  Element.prototype.getBoundingClientRect = function (this: Element): DOMRect {
    if (isScroller(this)) return { top: 0, bottom: CLIENT_H, left: 0, right: 300, width: 300, height: CLIENT_H, x: 0, y: 0, toJSON: () => ({}) };
    const key = this.getAttribute("data-block");
    if (key !== null) {
      const all = Array.from(this.closest('[data-testid="convview-scroll"]')?.querySelectorAll("[data-block]") ?? []);
      const idx = all.indexOf(this);
      const top = CAPTION_H + idx * BLOCK_H - (scrollTops.get(this.closest('[data-testid="convview-scroll"]') as Element) ?? 0);
      return { top, bottom: top + BLOCK_H, left: 0, right: 300, width: 300, height: BLOCK_H, x: 0, y: top, toJSON: () => ({}) };
    }
    const block = this.hasAttribute("data-turn") ? this.closest("[data-block]") : null;
    if (block) {
      const turns = Array.from(block.querySelectorAll("[data-turn]"));
      const h = BLOCK_H / turns.length;
      const top = block.getBoundingClientRect().top + turns.indexOf(this) * h;
      return { top, bottom: top + h, left: 0, right: 300, width: 300, height: h, x: 0, y: top, toJSON: () => ({}) };
    }
    return protoRect.call(this);
  };
}

function restoreLayout(): void {
  for (const [name, d] of Object.entries(descs)) {
    if (d) Object.defineProperty(Element.prototype, name, d);
    else delete (Element.prototype as unknown as Record<string, unknown>)[name];
  }
  Element.prototype.getBoundingClientRect = protoRect;
}

beforeEach(installLayout);
afterEach(() => {
  cleanup();
  restoreLayout();
  convRenderProbe.current = null;
});

// ----------------------------------------------------------------- fixtures

const tool = (headline: string, preview: string, raw: string): Item =>
  ({
    item: "ToolCall",
    name: "Bash",
    kind: "other",
    headline,
    input_view: { kind: "Small", pretty: "" },
    result: { preview, is_error: false, raw },
    unpaired: false,
    path_for_link: null,
  }) as Item;

/** n human+assistant pairs starting at ordinal `from` (even = human). */
function pairs(from: number, n: number): Turn[] {
  const out: Turn[] = [];
  for (let i = 0; i < n; i += 1) {
    out.push(mkTurn(from + i * 2, { items: [{ item: "Prose", text: `prompt ${from + i * 2}` }] }));
    out.push(mkTurn(from + i * 2 + 1, { role: "assistant", items: [{ item: "Prose", text: `answer ${from + i * 2 + 1}` }] }));
  }
  return out;
}

interface Over {
  turns: Turn[];
  canLoadOlder?: boolean;
  loadingOlder?: boolean;
  onLoadOlder?: () => void;
  states?: KindStates;
  linkCtx?: LinkCtx;
}

function list(o: Over): ReactElement {
  const g = groupTurns(o.turns);
  return (
    <ConvViewList
      blocks={g.blocks}
      hiddenSubagent={0}
      visibleCount={g.visibleTurns}
      total={500}
      canLoadOlder={o.canLoadOlder ?? true}
      loadingOlder={o.loadingOlder ?? false}
      onLoadOlder={o.onLoadOlder ?? (() => undefined)}
      states={o.states ?? DEFAULT_KIND_STATES}
      linkCtx={o.linkCtx ?? EMPTY_CTX}
      presumed={false}
      place={null}
      onPlace={() => undefined}
      onAtEnd={() => undefined}
    />
  );
}

const scroller = (c: HTMLElement): HTMLElement => c.querySelector('[data-testid="convview-scroll"]') as HTMLElement;
/** A scroll the operator made: a wheel on the list, then the scroll event. */
function scrollTo(c: HTMLElement, y: number, byOperator = true): void {
  const el = scroller(c);
  if (byOperator) fireEvent.wheel(el);
  scrollTops.set(el, y);
  fireEvent.scroll(el);
}

// ----------------------------------------------------------------- scroll-up loading

describe("older turns load from a scroll near the top", () => {
  it("mounting alone loads nothing, even though the list starts near the top", () => {
    const onLoadOlder = vi.fn();
    render(list({ turns: pairs(100, 6), onLoadOlder }));
    expect(onLoadOlder).not.toHaveBeenCalled();
  });

  it("a scroll that leaves the top within 1.5 screens loads once; further scrolls wait for the load", () => {
    const onLoadOlder = vi.fn();
    const { container } = render(list({ turns: pairs(100, 6), onLoadOlder }));
    scrollTo(container, 100);
    expect(onLoadOlder).toHaveBeenCalledTimes(1);
    scrollTo(container, 90);
    scrollTo(container, 80);
    expect(onLoadOlder).toHaveBeenCalledTimes(1);
  });

  it("a scroll the list made itself (no input on it) never loads, even near the top", () => {
    const onLoadOlder = vi.fn();
    const { container } = render(list({ turns: pairs(100, 6), onLoadOlder }));
    scrollTo(container, 10, false);
    expect(onLoadOlder).not.toHaveBeenCalled();
    // The same scroll right after a wheel on the list does.
    scrollTo(container, 10);
    expect(onLoadOlder).toHaveBeenCalledTimes(1);
  });

  it("a scroll key or a touch move counts as operator intent", () => {
    const onLoadOlder = vi.fn();
    const { container } = render(list({ turns: pairs(100, 6), onLoadOlder }));
    const el = scroller(container);
    fireEvent.keyDown(el, { key: "a" });
    scrollTops.set(el, 10);
    fireEvent.scroll(el);
    expect(onLoadOlder).not.toHaveBeenCalled();
    fireEvent.keyDown(el, { key: "PageUp" });
    scrollTops.set(el, 11);
    fireEvent.scroll(el);
    expect(onLoadOlder).toHaveBeenCalledTimes(1);
  });

  it("an auto load that never renders loadingOlder does not latch the trigger", () => {
    vi.useFakeTimers();
    try {
      const onLoadOlder = vi.fn();
      const { container } = render(list({ turns: pairs(100, 6), onLoadOlder }));
      scrollTo(container, 100);
      expect(onLoadOlder).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(1100);
      scrollTo(container, 90);
      expect(onLoadOlder).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("a scroll in the middle of the list does not load", () => {
    const onLoadOlder = vi.fn();
    const { container } = render(list({ turns: pairs(100, 6), onLoadOlder }));
    scrollTo(container, 2000);
    scrollTo(container, CLIENT_H * 1.5 + 1);
    expect(onLoadOlder).not.toHaveBeenCalled();
  });

  it("nothing loads when there is nothing older or a load is already running", () => {
    const a = vi.fn();
    const r1 = render(list({ turns: pairs(100, 6), onLoadOlder: a, canLoadOlder: false }));
    scrollTo(r1.container, 10);
    r1.unmount();
    const b = vi.fn();
    const r2 = render(list({ turns: pairs(100, 6), onLoadOlder: b, loadingOlder: true }));
    scrollTo(r2.container, 10);
    expect(a).not.toHaveBeenCalled();
    expect(b).not.toHaveBeenCalled();
  });

  it("after the prepend the block being read keeps its offset", () => {
    const first = pairs(100, 6);
    let host!: ReturnType<typeof render>;
    const onLoadOlder = vi.fn(() => {
      host.rerender(list({ turns: [...pairs(88, 6), ...first], onLoadOlder }));
    });
    host = render(list({ turns: first, onLoadOlder }));
    const c = host.container;
    scrollTops.set(scroller(c), 100);
    fireEvent.wheel(scroller(c));
    const readingKey = "t-000000000100";
    const rel = (): number => {
      const b = c.querySelector(`[data-block="${readingKey}"]`) as HTMLElement;
      return b.getBoundingClientRect().top - scroller(c).getBoundingClientRect().top;
    };
    const before = rel();
    expect(before).toBe(CAPTION_H - 100);
    fireEvent.scroll(scroller(c));
    expect(onLoadOlder).toHaveBeenCalledTimes(1);
    expect(c.querySelectorAll("[data-block]")).toHaveLength(12);
    expect(rel()).toBe(before);
    expect(scrollTops.get(scroller(c))).toBe(100 + 6 * BLOCK_H);
  });
});

// ----------------------------------------------------------------- folded bodies

describe("folded bodies are not in the DOM", () => {
  const withTool = mkTurn(1, { role: "assistant", items: [tool("npm test", "12 passed", "log line one\nlog line two")] });
  const prompt = mkTurn(0, { items: [{ item: "Prose", text: "run the tests" }] });

  it("a folded tool item renders a fold line only: no show-full control, no raw result", () => {
    const { container } = render(list({ turns: [prompt, withTool] }));
    expect(container.querySelectorAll('[data-testid="convview-fold"]')).toHaveLength(1);
    expect(container.querySelector('[data-testid="convview-show-full"]')).toBeNull();
    expect(container.querySelector('[data-testid="convview-raw"]')).toBeNull();
    expect(container.textContent).not.toContain("log line one");
  });

  it("an open tool item has the show-full control but no raw result until it is clicked", () => {
    const { container } = render(list({ turns: [prompt, withTool], states: { ...DEFAULT_KIND_STATES, tools: "open" } }));
    expect(container.querySelector('[data-testid="convview-show-full"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="convview-raw"]')).toBeNull();
    fireEvent.click(container.querySelector('[data-testid="convview-show-full"]') as HTMLElement);
    expect(container.querySelector('[data-testid="convview-raw"]')?.textContent).toBe("log line one\nlog line two");
  });

  it("a folded prose item renders no Markdown tree; open, it does", () => {
    const md = mkTurn(1, { role: "assistant", items: [{ item: "Prose", text: "some **strong** words" }] });
    const folded = render(list({ turns: [prompt, md], states: { ...DEFAULT_KIND_STATES, claude: "folded" } }));
    expect(folded.container.querySelector("strong")).toBeNull();
    expect(folded.container.querySelectorAll('[data-testid="convview-fold"]')).toHaveLength(1);
    folded.unmount();
    const open = render(list({ turns: [prompt, md] }));
    expect(open.container.querySelector("strong")?.textContent).toBe("strong");
  });
});

// ----------------------------------------------------------------- row stability

describe("a capture re-renders only the turns that changed", () => {
  function counted(): { seen: string[] } {
    const seen: string[] = [];
    convRenderProbe.current = (id) => seen.push(id);
    return { seen };
  }

  it("a changed last turn re-renders that turn only; an appended turn renders only itself", () => {
    const base = pairs(0, 4); // 8 turns, 4 blocks
    const { seen } = counted();
    const r = render(list({ turns: base }));
    expect(new Set(seen).size).toBe(8);
    seen.length = 0;

    // The newest turn grew (a new capture): fresh object for it, the held objects for the rest.
    const grown = mkTurn(7, { role: "assistant", items: [{ item: "Prose", text: "answer 7, now longer" }] });
    r.rerender(list({ turns: [...base.slice(0, 7), grown] }));
    expect(seen).toEqual([grown.id]);
    seen.length = 0;

    // A new turn is appended: only it renders.
    const added = mkTurn(8, { items: [{ item: "Prose", text: "prompt 8" }] });
    r.rerender(list({ turns: [...base.slice(0, 7), grown, added] }));
    expect(seen).toEqual([added.id]);
  });

  it("CVRICH1: a work run that grows re-renders only the turn that holds its row; the turns it covers never render", () => {
    const base = pairs(0, 2);
    const prompt = mkTurn(4, { items: [{ item: "Prose", text: "prompt 4" }] });
    const first = mkTurn(5, { role: "assistant", items: [tool("one", "ok", ""), tool("two", "ok", "")] });
    const second = mkTurn(6, { role: "assistant", items: [tool("three", "ok", "")] });
    const { seen } = counted();
    const r = render(list({ turns: [...base, prompt, first, second] }));
    // The second turn is wholly inside the run that starts in the first: it is never rendered.
    expect(new Set(seen)).toEqual(new Set([...base.map((t) => t.id), prompt.id, first.id]));
    expect(r.container.querySelector('[data-testid="convview-work"]')?.textContent).toContain("3 steps");
    seen.length = 0;

    // A capture appends one more step: the row's count changes, so its turn renders; nothing else does.
    const third = mkTurn(7, { role: "assistant", items: [tool("four", "ok", "")] });
    r.rerender(list({ turns: [...base, prompt, first, second, third] }));
    expect(seen).toEqual([first.id]);
    expect(r.container.querySelector('[data-testid="convview-work"]')?.textContent).toContain("4 steps");
    seen.length = 0;

    // The answer arrives: the run is unchanged, so only the new turn renders.
    const answer = mkTurn(8, { role: "assistant", items: [{ item: "Prose", text: "answer 8" }] });
    r.rerender(list({ turns: [...base, prompt, first, second, third, answer] }));
    expect(seen).toEqual([answer.id]);
    seen.length = 0;

    // Opening the run renders the turn with the row and the two turns that were covered.
    fireEvent.click(r.container.querySelector('[data-testid="convview-work"]') as HTMLElement);
    expect(new Set(seen)).toEqual(new Set([first.id, second.id, third.id]));
  });

  it("expanding one fold line re-renders only the turn that holds it", () => {
    const base = pairs(0, 3);
    const toolTurn = mkTurn(3, { role: "assistant", items: [tool("one", "ok", "raw one")] });
    const turns = [...base.slice(0, 3), toolTurn, ...base.slice(4)];
    const { seen } = counted();
    const r = render(list({ turns }));
    seen.length = 0;
    fireEvent.click(r.container.querySelector('[data-testid="convview-fold"]') as HTMLElement);
    expect(new Set(seen)).toEqual(new Set([toolTurn.id]));
    expect(r.container.querySelector('[data-testid="convview-show-full"]')).not.toBeNull();
  });

  it("new link lists re-render the rows (decoration) without remounting them", () => {
    const base = pairs(0, 3);
    const r = render(list({ turns: base }));
    const nodeBefore = r.container.querySelector(`[data-turn="${base[1].id}"]`);
    const ctx: LinkCtx = { ...EMPTY_CTX, files: new Map([["src/a.ts", { path: "src/a.ts" } as never]]) };
    r.rerender(list({ turns: base, linkCtx: ctx }));
    expect(r.container.querySelector(`[data-turn="${base[1].id}"]`)).toBe(nodeBefore);
  });
});
