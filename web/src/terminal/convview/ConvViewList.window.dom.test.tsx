// @vitest-environment jsdom
// The windowed list: an agent's run of hundreds of turns under one prompt mounts only the turns near
// the screen, and everything a reader relies on holds across the turns that are not mounted (the
// reading place, a jump, the end, folds, a selection, the keyboard). jsdom has no layout, so a small
// one is stubbed: a header, then the turns under one another, each TURN_H px tall unless `tall` says
// otherwise. A windowed row stands where its transform puts it, and is as tall as its turns. Plain
// lists stand in the same layout, so the step from one to the other is covered too.

import { StrictMode, createRef, type ReactElement, type Ref, type RefObject } from "react";
import { flushSync } from "react-dom";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { ConvRunContext, type ConvRunValue } from "./ConvRun";
import { ConvHighlightContext, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvViewList, WINDOW_TURNS, convRenderProbe, type ConvListHandle, type ConvPlace } from "./ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns } from "./convKinds";
import { EMPTY_CTX } from "./convLinks";
import { mkTurn } from "./convTurnsFixture.testutil";

const VIEW_H = 500;
const HEAD_H = 50;
const TURN_H = 50;
/** What a list in this layout may mount: the ten turns in view, and the rows around them. */
const MAX_MOUNTED = 70;

// ----------------------------------------------------------------- layout stub

const tall = new Map<string, number>();
const tops = new WeakMap<Element, number>();
const isScroller = (e: Element): boolean => e.getAttribute("data-testid") === "convview-scroll";
const heightOf = (turn: Element): number => tall.get(turn.getAttribute("data-turn") ?? "") ?? TURN_H;
const turnsOf = (e: Element): Element[] => Array.from(e.querySelectorAll("[data-turn]"));
const sum = (turns: readonly Element[]): number => turns.reduce((n, t) => n + heightOf(t), 0);
const startOf = (row: Element): number => Number(/translateY\((-?[\d.]+)px\)/.exec((row as HTMLElement).style.transform)?.[1] ?? 0);

function contentH(scroller: Element): number {
  const virt = scroller.querySelector<HTMLElement>(".kb-convview__virt");
  if (!virt) return HEAD_H + sum(turnsOf(scroller));
  const ends = Array.from(virt.querySelectorAll(".kb-convview__vrow")).map((r) => startOf(r) + sum(turnsOf(r)));
  return HEAD_H + Math.max(parseFloat(virt.style.height), ...ends);
}
const maxTop = (scroller: Element): number => Math.max(0, contentH(scroller) - VIEW_H);
/** Where the scroller stands. A browser takes the offset back when the content gets shorter. */
const topOf = (scroller: Element): number => Math.min(tops.get(scroller) ?? 0, maxTop(scroller));

const protoRect = Element.prototype.getBoundingClientRect;
const descs = {
  clientHeight: Object.getOwnPropertyDescriptor(Element.prototype, "clientHeight")!,
  scrollHeight: Object.getOwnPropertyDescriptor(Element.prototype, "scrollHeight")!,
  scrollTop: Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop")!,
};
const offsetHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetHeight")!;
const protoScrollTo = Object.getOwnPropertyDescriptor(Element.prototype, "scrollTo");
const rect = (top: number, h: number): DOMRect => ({ top, bottom: top + h, left: 0, right: 300, width: 300, height: h, x: 0, y: top, toJSON: () => ({}) });

function installLayout(): void {
  const def = (name: keyof typeof descs, get: (e: Element) => number, set?: (e: Element, v: number) => void): void => {
    const orig = descs[name];
    Object.defineProperty(Element.prototype, name, {
      configurable: true,
      get(this: Element) {
        return isScroller(this) ? get(this) : orig.get!.call(this);
      },
      set(this: Element, v: number) {
        if (isScroller(this)) set?.(this, v);
        else orig.set?.call(this, v);
      },
    });
  };
  def("clientHeight", () => VIEW_H);
  def("scrollHeight", contentH);
  def("scrollTop", topOf, (e, v) => tops.set(e, Math.max(0, Math.min(v, maxTop(e)))));
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
    configurable: true,
    get(this: HTMLElement) {
      return this.classList.contains("kb-convview__vrow") ? sum(turnsOf(this)) : offsetHeight.get!.call(this);
    },
  });
  // jsdom has no Element.scrollTo: the virtualizer corrects the offset with it.
  Object.defineProperty(Element.prototype, "scrollTo", {
    configurable: true,
    value(this: Element, o: ScrollToOptions) {
      this.scrollTop = o.top ?? 0;
    },
  });
  Element.prototype.getBoundingClientRect = function (this: Element): DOMRect {
    if (isScroller(this)) return rect(0, VIEW_H);
    const scroller = this.hasAttribute("data-turn") ? this.closest('[data-testid="convview-scroll"]') : null;
    if (!scroller) return protoRect.call(this);
    const row = this.closest(".kb-convview__vrow");
    const all = turnsOf(row ?? scroller);
    return rect(HEAD_H + (row ? startOf(row) : 0) + sum(all.slice(0, all.indexOf(this))) - topOf(scroller), heightOf(this));
  };
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "requestAnimationFrame", "cancelAnimationFrame"] });
  tall.clear();
  installLayout();
});
afterEach(() => {
  cleanup();
  document.getSelection()?.removeAllRanges();
  vi.useRealTimers();
  convRenderProbe.current = null;
  for (const [name, d] of Object.entries(descs)) Object.defineProperty(Element.prototype, name, d);
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", offsetHeight);
  if (protoScrollTo) Object.defineProperty(Element.prototype, "scrollTo", protoScrollTo);
  else delete (Element.prototype as unknown as Record<string, unknown>).scrollTo;
  Element.prototype.getBoundingClientRect = protoRect;
});

// ----------------------------------------------------------------- fixtures

const prose = (text: string): Item => ({ item: "Prose", text });
const tool = (headline: string, raw = ""): Item =>
  ({
    item: "ToolCall",
    name: "Read",
    kind: "other",
    headline,
    input_view: { kind: "Small", pretty: "" },
    result: { preview: "ok", is_error: false, raw },
    unpaired: false,
    path_for_link: null,
  }) as Item;
const id = (n: number): string => mkTurn(n).id;
const asst = (n: number, items: Item[] = [prose(`answer ${n}`)]): Turn => mkTurn(n, { role: "assistant", items });
/** An agent's run: the turns `from..to` (exclusive), of which only turn 0 is the operator's. */
const run = (from: number, to: number): Turn[] => Array.from({ length: to - from }, (_, i) => (from + i === 0 ? mkTurn(0) : asst(from + i)));

interface Opts {
  handle?: Ref<ConvListHandle>;
  place?: ConvPlace | null;
  onPlace?: (p: ConvPlace) => void;
  onAtEnd?: (at: boolean) => void;
  followKey?: string;
  foldWork?: boolean;
  hl?: ConvHighlight;
}

function list(turns: readonly Turn[], o: Opts = {}): ReactElement {
  const g = groupTurns(turns);
  return (
    <ConvHighlightContext.Provider value={o.hl ?? NO_HIGHLIGHT}>
      <ConvViewList
        ref={o.handle}
        blocks={g.blocks}
        hiddenSubagent={0}
        visibleCount={g.visibleTurns}
        total={1000}
        canLoadOlder
        loadingOlder={false}
        onLoadOlder={() => undefined}
        states={DEFAULT_KIND_STATES}
        linkCtx={EMPTY_CTX}
        presumed={false}
        place={o.place ?? null}
        onPlace={o.onPlace ?? (() => undefined)}
        onAtEnd={o.onAtEnd ?? (() => undefined)}
        {...(o.followKey === undefined ? {} : { followKey: o.followKey })}
        {...(o.foldWork === undefined ? {} : { foldWork: o.foldWork })}
      />
    </ConvHighlightContext.Provider>
  );
}

const scroller = (c: HTMLElement): HTMLElement => c.querySelector<HTMLElement>('[data-testid="convview-scroll"]')!;
const turnEl = (c: HTMLElement, n: number): HTMLElement | null => c.querySelector<HTMLElement>(`[data-turn="${id(n)}"]`);
const mounted = (c: HTMLElement): string[] => turnsOf(c).map((t) => t.getAttribute("data-turn") ?? "");
const windowed = (c: HTMLElement): boolean => c.querySelector(".kb-convview__virt") !== null;
/** Px from the list's top edge to the turn; NaN when it is not mounted. */
const rel = (c: HTMLElement, n: number): number => turnEl(c, n)?.getBoundingClientRect().top ?? Number.NaN;
const frames = (): void => act(() => void vi.advanceTimersByTime(200));
/** The reader's own scroll: a wheel, the new offset, the scroll event, the frames after it. */
function readerScroll(c: HTMLElement, y: number): void {
  const el = scroller(c);
  fireEvent.wheel(el);
  el.scrollTop = y;
  fireEvent.scroll(el);
  frames();
}
/** The first turn that is not wholly above the edge. */
function atEdge(c: HTMLElement): number {
  const t = turnsOf(c).find((e) => e.getBoundingClientRect().bottom > 0)!;
  return Number((t.getAttribute("data-turn") ?? "").replace("t-", ""));
}

// ----------------------------------------------------------------- what is mounted

describe("a long run under one prompt", () => {
  it("mounts only the turns near the screen, opens at its end, and never renders the rest", () => {
    const seen = new Set<string>();
    convRenderProbe.current = (t) => seen.add(t);
    const { container } = render(list(run(0, 600)));
    frames();
    expect(mounted(container).length).toBeGreaterThan(10);
    expect(mounted(container).length).toBeLessThanOrEqual(MAX_MOUNTED);
    expect(seen.size).toBeLessThanOrEqual(2 * MAX_MOUNTED);
    expect(mounted(container).at(-1)).toBe(id(599));
    expect(rel(container, 599)).toBe(VIEW_H - TURN_H);
    readerScroll(container, 12_000);
    expect(mounted(container).length).toBeLessThanOrEqual(MAX_MOUNTED);
    expect(turnEl(container, 599)).toBeNull();
  });

  it("says in every row which turns it holds, and how many rows there are", () => {
    const { container } = render(list(run(0, 600)));
    frames();
    const rows = Array.from(container.querySelectorAll('[role="article"]'));
    expect(rows.length).toBeGreaterThan(1);
    const last = rows[rows.length - 1];
    expect(last.getAttribute("aria-label")).toBe("Turns 591 to 600 of 600");
    expect(last.getAttribute("aria-posinset")).toBe(last.getAttribute("aria-setsize"));
    // One line under the exchange: every row but the last is a part of it.
    expect(Array.from(container.querySelectorAll('[data-testid="convview-block"]')).filter((b) => !b.classList.contains("kb-convview__block--part"))).toEqual([
      last.firstElementChild,
    ]);
  });

  it("a list that is short enough is drawn whole, one block per prompt, with nothing added", () => {
    const { container } = render(list(run(0, WINDOW_TURNS)));
    frames();
    expect(windowed(container)).toBe(false);
    expect(mounted(container)).toHaveLength(WINDOW_TURNS);
    const blocks = container.querySelectorAll('[data-testid="convview-block"]');
    expect(blocks).toHaveLength(1);
    expect(blocks[0].className).toBe("kb-convview__block");
    expect(blocks[0].getAttribute("data-block")).toBe(id(0));
    expect(blocks[0].parentElement?.attributes).toHaveLength(0);
  });
});

// ----------------------------------------------------------------- going to a turn

describe("jumping to a turn", () => {
  it.each([3, 250, 480])("puts turn %i at the top edge, mounted or not", (n) => {
    const handle = createRef<ConvListHandle>();
    const { container } = render(list(run(0, 600), { handle }));
    frames();
    let ok = false;
    act(() => {
      ok = handle.current!.jumpTo(id(n));
    });
    expect(ok).toBe(true);
    expect(Math.abs(rel(container, n))).toBeLessThanOrEqual(1);
    frames();
    expect(Math.abs(rel(container, n))).toBeLessThanOrEqual(1);
    expect(mounted(container).length).toBeLessThanOrEqual(MAX_MOUNTED);
  });

  it("lands right after another scroll that has sent no event yet", () => {
    const handle = createRef<ConvListHandle>();
    const { container } = render(list(run(0, 600), { handle }));
    frames();
    scroller(container).scrollTop = 100;
    act(() => void handle.current!.jumpTo(id(250)));
    expect(Math.abs(rel(container, 250))).toBeLessThanOrEqual(1);
  });

  it("goes to the turn itself in a plain list too, and says no for one that is not loaded", () => {
    const handle = createRef<ConvListHandle>();
    const { container } = render(list(run(0, 40), { handle }));
    frames();
    act(() => void handle.current!.jumpTo(id(12)));
    frames();
    expect(rel(container, 12)).toBe(0);
    expect(handle.current!.jumpTo(id(900))).toBe(false);
    expect(rel(container, 12)).toBe(0);
  });

  it("finds a hit inside a folded run: the turn is drawn once the hit opens it, and is then at the edge", () => {
    const handle = createRef<ConvListHandle>();
    const work = [mkTurn(0), ...Array.from({ length: 300 }, (_, i) => asst(1 + i, [tool(`step ${1 + i}`)])), ...run(301, 600)];
    const r = render(list(work, { handle }));
    frames();
    act(() => void handle.current!.jumpTo(id(200)));
    // Folded, the run's own row stands for the step.
    expect(turnEl(r.container, 200)).toBeNull();
    expect(Math.abs(rel(r.container, 1))).toBeLessThanOrEqual(1);
    r.rerender(list(work, { handle, hl: { query: "step", activeKey: `${id(200)}:0` } }));
    expect(turnEl(r.container, 200)?.querySelector('mark[data-active="true"]')?.textContent).toBe("step");
    expect(Math.abs(rel(r.container, 200))).toBeLessThanOrEqual(1);
  });

  it("lets go when something else moves the list: Find's scroll to its mark is not undone", () => {
    const handle = createRef<ConvListHandle>();
    const { container } = render(list(run(0, 600), { handle }));
    frames();
    act(() => void handle.current!.jumpTo(id(250)));
    const to = scroller(container).scrollTop - 130;
    scroller(container).scrollTop = to;
    frames();
    expect(scroller(container).scrollTop).toBe(to);
  });
});

// ----------------------------------------------------------------- the reading place

describe("older turns that load above the turn being read", () => {
  // [held from, loaded from, windowed before, windowed after]
  it.each([
    [40, 10, false, false],
    [40, 0, false, true],
    [200, 160, true, true],
  ])("a run held from turn %i keeps its place when the turns from %i arrive", (from, older, before, after) => {
    const end = before ? 600 : 70;
    const r = render(list(run(from, end)));
    frames();
    readerScroll(r.container, 230);
    expect(windowed(r.container)).toBe(before);
    const n = atEdge(r.container);
    const was = rel(r.container, n);
    expect(was).toBeLessThan(0);
    r.rerender(list(run(older, end)));
    expect(windowed(r.container)).toBe(after);
    expect(Math.abs(rel(r.container, n) - was)).toBeLessThanOrEqual(1);
    frames();
    expect(Math.abs(rel(r.container, n) - was)).toBeLessThanOrEqual(1);
    expect(mounted(r.container).length).toBeLessThanOrEqual(MAX_MOUNTED);
  });

  it("a list that becomes windowed keeps its place when its turns are far taller than guessed", () => {
    for (let n = 0; n <= WINDOW_TURNS; n += 1) tall.set(id(n), 500);
    const r = render(list(run(0, WINDOW_TURNS)));
    frames();
    readerScroll(r.container, 12_600);
    const n = atEdge(r.container);
    const was = rel(r.container, n);
    expect(was).toBeLessThan(0);
    r.rerender(list(run(0, WINDOW_TURNS + 1)));
    expect(windowed(r.container)).toBe(true);
    expect(Math.abs(rel(r.container, n) - was)).toBeLessThanOrEqual(1);
    frames();
    expect(Math.abs(rel(r.container, n) - was)).toBeLessThanOrEqual(1);
  });

  it("holds the answer in view when the run above it turns out to begin higher up", () => {
    const steps = (from: number, to: number): Turn[] => Array.from({ length: to - from }, (_, i) => asst(from + i, [tool(`step ${from + i}`)]));
    const held = [...steps(40, 45), ...run(45, 70)];
    const r = render(list(held));
    frames();
    readerScroll(r.container, 20);
    const was = rel(r.container, 45);
    expect(atEdge(r.container)).toBe(40);
    r.rerender(list([asst(31), ...steps(32, 40), ...held]));
    frames();
    // The held list's first turn is inside the longer run now, and has no row.
    expect(turnEl(r.container, 40)).toBeNull();
    expect(Math.abs(rel(r.container, 45) - was)).toBeLessThanOrEqual(1);
  });

  it("keeps a reader at the end at the end", () => {
    const r = render(list(run(560, 600)));
    frames();
    r.rerender(list(run(0, 600)));
    frames();
    expect(rel(r.container, 599)).toBe(VIEW_H - TURN_H);
  });
});

describe("the remembered place", () => {
  it("is reported by turn and opens the list there again", () => {
    const places: ConvPlace[] = [];
    const first = render(list(run(0, 600), { onPlace: (p) => places.push(p) }));
    frames();
    readerScroll(first.container, 9_000);
    const n = atEdge(first.container);
    const was = rel(first.container, n);
    const place = places.at(-1)!;
    expect(place).toMatchObject({ turnId: id(0), ordinal: 0, at: id(n) });
    first.unmount();
    const { container } = render(list(run(0, 600), { place }));
    frames();
    expect(Math.abs(rel(container, n) - was)).toBeLessThanOrEqual(1);
  });

  it("kept by exchange alone still opens at its turn", () => {
    const { container } = render(list(run(0, 600), { place: { turnId: id(0), ordinal: 0, path: [300], above: 0, gap: 0 } }));
    frames();
    expect(Math.abs(rel(container, 300))).toBeLessThanOrEqual(1);
  });
});

// ----------------------------------------------------------------- another width

describe("the text wraps again under a drag of the column's edges", () => {
  it.each([
    [600, true],
    [60, false],
  ])("keeps the turn being read where it is, and the end at the end (%i turns)", (count, inWindow) => {
    const handle = createRef<ConvListHandle>();
    const r = render(list(run(0, count), { handle }));
    frames();
    expect(windowed(r.container)).toBe(inWindow);
    const wrap = (h: number): void => {
      for (let n = 0; n < count; n += 1) tall.set(id(n), h);
      act(() => handle.current!.rewrapped());
    };
    wrap(80);
    frames();
    expect(rel(r.container, count - 1)).toBe(VIEW_H - 80);

    readerScroll(r.container, scroller(r.container).scrollTop - 1_000);
    const n = atEdge(r.container);
    const share = rel(r.container, n) / 80;
    for (const h of [60, 40, 100]) {
      wrap(h);
      expect(Math.abs(rel(r.container, n) - share * h)).toBeLessThanOrEqual(1);
    }
    frames();
    expect(Math.abs(rel(r.container, n) - share * 100)).toBeLessThanOrEqual(1);
  });
});

// ----------------------------------------------------------------- the end

describe("following the end", () => {
  it("goes on while the last turn grows and while turns arrive; a reader who scrolled up is not moved", () => {
    const r = render(list(run(0, 600), { followKey: "1" }));
    frames();
    tall.set(id(599), 400);
    r.rerender(list([...run(0, 599), asst(599, [prose("much longer now")])], { followKey: "2" }));
    frames();
    expect(rel(r.container, 599)).toBe(VIEW_H - 400);
    // Back to its old height: jsdom has no ResizeObserver to tell the virtualizer of a new one.
    tall.clear();
    r.rerender(list(run(0, 603), { followKey: "3" }));
    frames();
    expect(rel(r.container, 602)).toBe(VIEW_H - TURN_H);

    readerScroll(r.container, scroller(r.container).scrollTop - 5_000);
    const n = atEdge(r.container);
    const was = rel(r.container, n);
    r.rerender(list(run(0, 606), { followKey: "4" }));
    frames();
    expect(rel(r.container, n)).toBe(was);
  });

  it("a turn that arrives in the same run is followed without a live tail as well", () => {
    const r = render(list(run(0, 30)));
    frames();
    r.rerender(list(run(0, 33)));
    frames();
    expect(rel(r.container, 32)).toBe(VIEW_H - TURN_H);
  });
});

// ----------------------------------------------------------------- what outlives an unmounted row

describe("a turn that is not mounted for a while", () => {
  const jump = (handle: RefObject<ConvListHandle | null>, n: number): void => {
    act(() => void handle.current!.jumpTo(id(n)));
    frames();
  };

  it("comes back with its opened items and its opened work run", () => {
    const handle = createRef<ConvListHandle>();
    const turns = [...run(0, 300), asst(300, [tool("first.ts"), tool("second.ts")]), asst(301), asst(302, [tool("alone.ts")]), ...run(303, 600)];
    const { container } = render(list(turns, { handle }));
    frames();
    jump(handle, 300);
    const row = turnEl(container, 300)!.querySelector<HTMLElement>('[data-testid="convview-work"]')!;
    fireEvent.click(row);
    fireEvent.click(turnEl(container, 302)!.querySelector<HTMLElement>('[data-testid="convview-fold"]')!);
    jump(handle, 3);
    expect(turnEl(container, 300)).toBeNull();
    jump(handle, 300);
    expect(turnEl(container, 300)!.querySelector('[data-testid="convview-work"]')?.getAttribute("aria-expanded")).toBe("true");
    expect(turnEl(container, 300)!.querySelectorAll('[data-testid="convview-fold"]')).toHaveLength(2);
    expect(turnEl(container, 302)!.querySelector('[data-testid="convview-toolline"]')?.textContent).toContain("alone.ts");
  });

  it("comes back with the results the reader opened and closed", () => {
    const handle = createRef<ConvListHandle>();
    const diff = "@@ -1 +1 @@\n-old line\n+new line";
    const turns = [...run(0, 300), asst(300, [tool("log.ts", "line one\nline two")]), asst(301), asst(302, [tool("edit.ts", diff)]), ...run(303, 600)];
    const { container } = render(list(turns, { handle }));
    frames();
    jump(handle, 300);
    const part = (n: number, testId: string): HTMLElement | null => turnEl(container, n)!.querySelector<HTMLElement>(`[data-testid="${testId}"]`);
    fireEvent.click(part(300, "convview-fold")!);
    fireEvent.click(part(302, "convview-fold")!);
    fireEvent.click(part(300, "convview-show-full")!);
    expect(part(300, "convview-raw")?.textContent).toBe("line one\nline two");
    // A diff opens by itself; this one the reader closes.
    expect(part(302, "convview-raw")).not.toBeNull();
    fireEvent.click(part(302, "convview-show-full")!);
    jump(handle, 3);
    expect(turnEl(container, 300)).toBeNull();
    jump(handle, 300);
    expect(part(300, "convview-raw")?.textContent).toBe("line one\nline two");
    expect(part(302, "convview-show-full")).not.toBeNull();
    expect(part(302, "convview-raw")).toBeNull();
  });

  it("stays mounted, in the same element, while it holds the selection", () => {
    const handle = createRef<ConvListHandle>();
    const { container } = render(list(run(0, 600), { handle }));
    frames();
    const el = turnEl(container, 595)!;
    const range = document.createRange();
    range.selectNodeContents(el);
    act(() => {
      document.getSelection()!.addRange(range);
      document.dispatchEvent(new Event("selectionchange"));
    });
    jump(handle, 3);
    expect(turnEl(container, 595)).toBe(el);
    expect(document.getSelection()!.toString()).toContain("answer 595");
    act(() => {
      document.getSelection()!.removeAllRanges();
      document.dispatchEvent(new Event("selectionchange"));
    });
    expect(turnEl(container, 595)).toBeNull();
  });

  it("stays mounted while the keyboard is on one of its controls", () => {
    const handle = createRef<ConvListHandle>();
    const { container } = render(list(run(0, 600), { handle }));
    frames();
    const copy = turnEl(container, 595)!.querySelector<HTMLElement>('[data-testid="convview-copy-answer"]')!;
    act(() => copy.focus());
    jump(handle, 3);
    expect(document.activeElement).toBe(copy);
    expect(mounted(container)).toContain(id(595));
    // The browser window loses the keyboard: a blur, but the control has it again with the window.
    fireEvent.focusOut(copy);
    expect(document.activeElement).toBe(copy);
    expect(mounted(container)).toContain(id(595));
  });

  it("stays mounted while the keyboard goes from one of its controls to the next", () => {
    const handle = createRef<ConvListHandle>();
    const { container } = render(list(run(0, 600), { handle }));
    frames();
    const copyOf = (n: number): HTMLElement => turnEl(container, n)!.querySelector<HTMLElement>('[data-testid="convview-copy-answer"]')!;
    const next = copyOf(596);
    act(() => copyOf(595).focus());
    jump(handle, 3);
    // A browser renders what the blur changed before it sends the focus.
    document.addEventListener("focusout", () => flushSync(() => undefined), { once: true });
    act(() => next.focus());
    expect(document.activeElement).toBe(next);
    expect(mounted(container)).toContain(id(596));
  });

  it("is not replaced by a windowed row while a button in it waits for its confirm", () => {
    const value: ConvRunValue = { state: "ready", run: () => Promise.resolve({ ok: true }) };
    const shown = (to: number): ReactElement => (
      <ConvRunContext.Provider value={value}>
        {list([...run(0, 59), asst(59, [prose("```bash\nnpm test\n```")]), ...run(60, to)])}
      </ConvRunContext.Provider>
    );
    const r = render(shown(WINDOW_TURNS));
    frames();
    const button = r.container.querySelector<HTMLElement>('[data-testid="convmd-run"]')!;
    fireEvent.click(button);
    expect(button.textContent).toBe("Confirm");
    r.rerender(shown(WINDOW_TURNS + 1));
    frames();
    expect(windowed(r.container)).toBe(false);
    expect(r.container.querySelector('[data-testid="convmd-run"]')).toBe(button);
    expect(button.textContent).toBe("Confirm");
    fireEvent.keyDown(document.body, { key: "Escape" });
    frames();
    expect(windowed(r.container)).toBe(true);
  });

  it("hands the keyboard to the list when the step to a windowed one replaces the control it was on", () => {
    const r = render(list(run(0, WINDOW_TURNS)));
    frames();
    act(() => turnEl(r.container, 59)!.querySelector<HTMLElement>('[data-testid="convview-copy-answer"]')!.focus());
    r.rerender(list(run(0, WINDOW_TURNS + 1)));
    frames();
    expect(windowed(r.container)).toBe(true);
    expect(document.activeElement).toBe(scroller(r.container));
  });
});

// ----------------------------------------------------------------- effects that run again

describe("a list whose effects are stopped and started again", () => {
  it("still reports the place and the end", () => {
    const places: ConvPlace[] = [];
    const ends: boolean[] = [];
    // StrictMode stops and starts every effect once after the mount, in the middle of the first hold.
    const place: ConvPlace = { turnId: id(0), ordinal: 0, at: id(10), path: [], above: 0, gap: 0 };
    const { container } = render(
      <StrictMode>{list(run(0, 40), { place, onPlace: (p) => places.push(p), onAtEnd: (at) => ends.push(at) })}</StrictMode>,
    );
    frames();
    expect(rel(container, 10)).toBe(0);
    readerScroll(container, 250);
    expect(places.at(-1)?.at).toBe(id(4));
    readerScroll(container, 100_000);
    expect(ends.at(-1)).toBe(true);
  });
});
