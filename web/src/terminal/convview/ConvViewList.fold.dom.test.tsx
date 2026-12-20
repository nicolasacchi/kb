// @vitest-environment jsdom
// CONVFOLD - folding is per block and reversible: a fold line opens one block, a chevron on the open
// block folds it again, the find holds its active hit open over a user fold, a kind chip flip clears
// that kind's overrides, the keyboard stays on the toggle, and the toggled block keeps its place.

import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import type { ReactElement } from "react";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { ConvPhoneContext } from "./ConvIcon";
import { ConvHighlightContext, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvViewList, WINDOW_BLOCKS, convRenderProbe } from "./ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns, type KindStates } from "./convKinds";
import { EMPTY_CTX } from "./convLinks";
import { mkTurn } from "./convTurnsFixture.testutil";

const tool = (headline: string, name = "Read"): Item =>
  ({
    item: "ToolCall",
    name,
    kind: name === "Bash" ? "shell" : "other",
    headline,
    input_view: { kind: "Small", pretty: "" },
    result: { preview: "ok", is_error: false, raw: "" },
    unpaired: false,
    path_for_link: null,
  }) as Item;

const prompt = mkTurn(0, { items: [{ item: "Prose", text: "run the tests" }] });
const answer = (items: Item[]): Turn => mkTurn(1, { role: "assistant", items });

interface Opts {
  states?: KindStates;
  hl?: ConvHighlight;
  phone?: boolean;
}

function list(turns: Turn[], o: Opts = {}): ReactElement {
  const g = groupTurns(turns);
  return (
    <ConvPhoneContext.Provider value={o.phone ?? false}>
      <ConvHighlightContext.Provider value={o.hl ?? NO_HIGHLIGHT}>
        <ConvViewList
          blocks={g.blocks}
          hiddenSubagent={0}
          visibleCount={turns.length}
          total={turns.length}
          canLoadOlder={false}
          loadingOlder={false}
          onLoadOlder={() => undefined}
          states={o.states ?? DEFAULT_KIND_STATES}
          linkCtx={EMPTY_CTX}
          presumed={false}
          place={null}
          onPlace={() => undefined}
          onAtEnd={() => undefined}
        />
      </ConvHighlightContext.Provider>
    </ConvPhoneContext.Provider>
  );
}

const q = (c: HTMLElement, id: string): HTMLElement | null => c.querySelector(`[data-testid="${id}"]`);
const all = (c: HTMLElement, id: string): HTMLElement[] => Array.from(c.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`));

afterEach(() => {
  cleanup();
  convRenderProbe.current = null;
});

describe("a block opened from its fold line folds again", () => {
  const turns = [prompt, answer([tool("a.ts"), tool("b.ts")])];

  it("round trips three times back to the same one-line stand-in", () => {
    const { container } = render(list(turns));
    const text = all(container, "convview-fold").map((f) => f.textContent);
    expect(text).toHaveLength(2);
    for (let round = 0; round < 3; round += 1) {
      fireEvent.click(all(container, "convview-fold")[0]);
      expect(all(container, "convview-toolline")).toHaveLength(1);
      expect(all(container, "convview-fold")).toHaveLength(1);
      fireEvent.click(q(container, "convview-toolfold")!);
      expect(all(container, "convview-toolline")).toHaveLength(0);
      expect(all(container, "convview-fold").map((f) => f.textContent)).toEqual(text);
    }
  });

  it("the tool head carries the chevron with aria-expanded and the tool name; the fold line says it is collapsed", () => {
    const { container } = render(list(turns));
    for (const f of all(container, "convview-fold")) expect(f.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(all(container, "convview-fold")[0]);
    const chev = q(container, "convview-toolfold")!;
    expect(chev.getAttribute("aria-expanded")).toBe("true");
    expect(chev.getAttribute("aria-label")).toBe("Fold Read");
    expect(chev.className).toContain("kb-cvtool__fold");
    // It sits on the head, before the dot and the name.
    expect(q(container, "convview-toolline")!.firstElementChild).toBe(chev);
  });

  it("a tool block that is open by its kind default has the chevron too and folds to the same line", () => {
    const { container } = render(list(turns, { states: { ...DEFAULT_KIND_STATES, tools: "open" } }));
    expect(all(container, "convview-toolfold")).toHaveLength(2);
    fireEvent.click(all(container, "convview-toolfold")[0]);
    expect(all(container, "convview-toolfold")).toHaveLength(1);
    expect(all(container, "convview-fold")).toHaveLength(1);
    expect(all(container, "convview-fold")[0].textContent).toContain("a.ts");
  });

  it("a non-tool block opened from its fold line gets a chevron; default-open prose gets none", () => {
    const prose = answer([{ item: "Prose", text: "all green" }]);
    const folded = render(list([prompt, prose], { states: { ...DEFAULT_KIND_STATES, claude: "folded" } }));
    expect(q(folded.container, "convview-itemfold")).toBeNull();
    fireEvent.click(all(folded.container, "convview-fold")[0]);
    const chev = q(folded.container, "convview-itemfold")!;
    expect(chev.getAttribute("aria-label")).toBe("Fold this line");
    expect(chev.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(chev);
    expect(q(folded.container, "convview-itemfold")).toBeNull();
    expect(all(folded.container, "convview-fold")).toHaveLength(1);
    folded.unmount();
    const open = render(list([prompt, prose]));
    expect(q(open.container, "convview-itemfold")).toBeNull();
    expect(q(open.container, "convview-toolfold")).toBeNull();
  });
});

describe("find versus a per-block fold", () => {
  const t = answer([tool("one.ts"), tool("two.ts")]);
  const turns = [prompt, t];
  // Tools open by default, so a user fold is a real override (not the kind default).
  const open = { ...DEFAULT_KIND_STATES, tools: "open" } as KindStates;

  it("the active hit re-opens a user-folded block with its chevron held; when the hit moves the fold applies again", () => {
    const r = render(list(turns, { states: open }));
    fireEvent.click(all(r.container, "convview-toolfold")[0]);
    expect(all(r.container, "convview-toolline")).toHaveLength(1);

    // The active hit lands in the folded block: it shows, held open.
    r.rerender(list(turns, { states: open, hl: { query: "one", activeKey: `${t.id}:0` } }));
    expect(all(r.container, "convview-toolline")).toHaveLength(2);
    const chev = all(r.container, "convview-toolfold")[0];
    expect(chev.getAttribute("aria-disabled")).toBe("true");
    expect(chev.getAttribute("title")).toBe("Held open by find");
    fireEvent.click(chev);
    expect(all(r.container, "convview-toolline")).toHaveLength(2);

    // The hit moves to the other block: the user's fold applies again to the first.
    r.rerender(list(turns, { states: open, hl: { query: "one", activeKey: `${t.id}:1` } }));
    expect(all(r.container, "convview-toolline")).toHaveLength(1);
    expect(q(r.container, "convview-toolline")!.textContent).toContain("two.ts");
    expect(all(r.container, "convview-fold")[0].textContent).toContain("one.ts");

    // Find closed: the fold stands.
    r.rerender(list(turns, { states: open }));
    expect(all(r.container, "convview-toolline")).toHaveLength(1);
  });

  it("a match that is not the active hit opens nothing", () => {
    const r = render(list(turns, { hl: { query: "one", activeKey: null } }));
    expect(all(r.container, "convview-toolline")).toHaveLength(0);
    expect(all(r.container, "convview-fold")).toHaveLength(2);
  });

  it("with no override a held block returns to its kind default when find closes", () => {
    const r = render(list(turns, { hl: { query: "two", activeKey: `${t.id}:1` } }));
    expect(all(r.container, "convview-toolline")).toHaveLength(1);
    expect(q(r.container, "convview-toolfold")!.getAttribute("aria-disabled")).toBe("true");
    r.rerender(list(turns));
    expect(all(r.container, "convview-toolline")).toHaveLength(0);
  });
});

describe("find versus a folded non-tool item", () => {
  const prose = answer([{ item: "Prose", text: "all green" }]);
  const turns = [prompt, prose];
  const claudeFolded = { ...DEFAULT_KIND_STATES, claude: "folded" } as KindStates;

  it("the active hit re-opens a folded item with a held chevron; moving on folds it again", () => {
    const r = render(list(turns, { states: claudeFolded }));
    expect(all(r.container, "convview-fold")).toHaveLength(1);
    expect(q(r.container, "convview-itemfold")).toBeNull();

    r.rerender(list(turns, { states: claudeFolded, hl: { query: "green", activeKey: `${prose.id}:0` } }));
    expect(all(r.container, "convview-fold")).toHaveLength(0);
    const chev = q(r.container, "convview-itemfold")!;
    expect(chev.getAttribute("aria-disabled")).toBe("true");
    expect(chev.getAttribute("title")).toBe("Held open by find");
    fireEvent.click(chev);
    expect(q(r.container, "convview-itemfold")).not.toBeNull();
    expect(all(r.container, "convview-fold")).toHaveLength(0);

    r.rerender(list(turns, { states: claudeFolded, hl: { query: "green", activeKey: null } }));
    expect(q(r.container, "convview-itemfold")).toBeNull();
    expect(all(r.container, "convview-fold")).toHaveLength(1);
  });

  it("an item opened by the user and then held by find keeps its chevron disabled; released, it folds", () => {
    const r = render(list(turns, { states: claudeFolded }));
    fireEvent.click(all(r.container, "convview-fold")[0]);
    r.rerender(list(turns, { states: claudeFolded, hl: { query: "green", activeKey: `${prose.id}:0` } }));
    const chev = q(r.container, "convview-itemfold")!;
    expect(chev.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(chev);
    expect(q(r.container, "convview-itemfold")).not.toBeNull();
    r.rerender(list(turns, { states: claudeFolded }));
    const free = q(r.container, "convview-itemfold")!;
    expect(free.getAttribute("aria-disabled")).toBeNull();
    expect(free.getAttribute("title")).toBe("Fold this line");
    fireEvent.click(free);
    expect(q(r.container, "convview-itemfold")).toBeNull();
  });
});

describe("a fold key is never spliced into a selector", () => {
  it("a key with a quote and a bracket toggles and keeps the focus on the replacing toggle", () => {
    const odd = mkTurn(1, { id: 't-a"]b\\c', role: "assistant", items: [tool("a.ts")] });
    const { container } = render(list([prompt, odd]));
    const fold = q(container, "convview-fold")!;
    fold.focus();
    expect(fold.getAttribute("data-fold-key")).toContain('"]');
    expect(() => fireEvent.click(fold)).not.toThrow();
    const chev = q(container, "convview-toolfold")!;
    expect(document.activeElement).toBe(chev);
    expect(() => fireEvent.click(chev)).not.toThrow();
    expect(document.activeElement).toBe(q(container, "convview-fold"));
  });
});

describe("the scroller leaves anchoring to the list", () => {
  it("convview.css turns the browser's scroll anchoring off on .kb-convview__scroll", () => {
    const nodeFs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
    const dir = decodeURIComponent(new URL("./", import.meta.url).pathname);
    const css = nodeFs.readFileSync(dir + "convview.css", "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    const at = css.indexOf(".kb-convview__scroll {");
    expect(at).toBeGreaterThanOrEqual(0);
    expect(css.slice(at, css.indexOf("}", at))).toContain("overflow-anchor: none");
  });
});

describe("kind chip versus a per-block override", () => {
  const t = answer([tool("a.ts"), tool("ls -la", "Bash")]);
  const turns = [prompt, t];
  const withTools = (s: "open" | "folded"): KindStates => ({ ...DEFAULT_KIND_STATES, tools: s });

  it("flipping a chip clears that kind's overrides and keeps every other kind's", () => {
    const r = render(list(turns, { states: withTools("folded") }));
    // Open the tools block (override) and the shell block (override of another kind).
    for (const f of all(r.container, "convview-fold")) fireEvent.click(f);
    expect(all(r.container, "convview-toolline")).toHaveLength(2);
    // Tools chip: closed -> open -> closed. The override must not survive the round trip.
    r.rerender(list(turns, { states: withTools("open") }));
    expect(all(r.container, "convview-toolline")).toHaveLength(2);
    r.rerender(list(turns, { states: withTools("folded") }));
    const lines = all(r.container, "convview-toolline");
    expect(lines).toHaveLength(1);
    expect(lines[0].textContent).toContain("ls -la");
    expect(all(r.container, "convview-fold")).toHaveLength(1);
    expect(all(r.container, "convview-fold")[0].textContent).toContain("a.ts");
  });

  it("a chip flip also drops a fold the user made on a default-open block", () => {
    const r = render(list(turns, { states: withTools("open") }));
    // Shell stays folded under this chip state: one fold line already, the Read call has a chevron.
    expect(all(r.container, "convview-fold")).toHaveLength(1);
    fireEvent.click(all(r.container, "convview-toolfold")[0]);
    expect(all(r.container, "convview-fold")).toHaveLength(2);
    r.rerender(list(turns, { states: withTools("folded") }));
    r.rerender(list(turns, { states: withTools("open") }));
    expect(all(r.container, "convview-fold")).toHaveLength(1);
    expect(all(r.container, "convview-toolfold")).toHaveLength(1);
  });
});

describe("focus", () => {
  const turns = [prompt, answer([tool("a.ts")])];

  it("a keyboard toggle leaves the focus on the toggle that replaced the one pressed, both ways", () => {
    const { container } = render(list(turns));
    const fold = q(container, "convview-fold")!;
    fold.focus();
    expect(document.activeElement).toBe(fold);
    fireEvent.click(fold);
    const chev = q(container, "convview-toolfold")!;
    expect(document.activeElement).toBe(chev);
    expect(chev.getAttribute("data-fold-key")).toBe(fold.getAttribute("data-fold-key"));
    fireEvent.click(chev);
    expect(document.activeElement).toBe(q(container, "convview-fold"));
  });

  it("a mouse click (mousedown prevented) never moves the focus", () => {
    const { container } = render(list(turns));
    const outside = document.createElement("input");
    document.body.appendChild(outside);
    outside.focus();
    const fold = q(container, "convview-fold")!;
    expect(fireEvent.mouseDown(fold)).toBe(false);
    fireEvent.click(fold);
    expect(document.activeElement).toBe(outside);
    const chev = q(container, "convview-toolfold")!;
    expect(fireEvent.mouseDown(chev)).toBe(false);
    fireEvent.click(chev);
    expect(document.activeElement).toBe(outside);
    outside.remove();
  });
});

describe("a toggle does not move what the operator is looking at", () => {
  const CLIENT_H = 500;
  const SHIFT = 37;
  const scrollTops = new WeakMap<Element, number>();
  const isScroller = (e: Element): boolean => e.getAttribute("data-testid") === "convview-scroll";
  const protoRect = Element.prototype.getBoundingClientRect;
  const descs = {
    clientHeight: Object.getOwnPropertyDescriptor(Element.prototype, "clientHeight"),
    scrollHeight: Object.getOwnPropertyDescriptor(Element.prototype, "scrollHeight"),
    scrollTop: Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop"),
    offsetHeight: Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetHeight"),
    offsetWidth: Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetWidth"),
  };
  const rect = (top: number, h: number): DOMRect => ({ top, bottom: top + h, left: 0, right: 300, width: 300, height: h, x: 0, y: top, toJSON: () => ({}) });

  beforeEach(() => {
    const def = (proto: object, name: string, get: (e: Element) => number, set?: (e: Element, v: number) => void) => {
      const orig = Object.getOwnPropertyDescriptor(proto, name) ?? descs[name as keyof typeof descs];
      Object.defineProperty(proto, name, {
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
    def(Element.prototype, "clientHeight", () => CLIENT_H);
    def(Element.prototype, "scrollHeight", () => 5000);
    def(Element.prototype, "scrollTop", (e) => scrollTops.get(e) ?? 0, (e, v) => scrollTops.set(e, v));
    def(HTMLElement.prototype, "offsetHeight", () => CLIENT_H);
    def(HTMLElement.prototype, "offsetWidth", () => 300);
    Element.prototype.getBoundingClientRect = function (this: Element): DOMRect {
      if (isScroller(this)) return rect(0, CLIENT_H);
      // The toggle: once a block is open its chevron sits SHIFT px lower than its fold line did.
      if (this.hasAttribute("data-fold-key")) {
        const opened = this.getAttribute("data-testid") !== "convview-fold";
        return rect(100 + (opened ? SHIFT : 0) - (scrollTops.get(this.closest('[data-testid="convview-scroll"]') as Element) ?? 0), 20);
      }
      return protoRect.call(this);
    };
  });

  afterEach(() => {
    for (const n of ["clientHeight", "scrollHeight", "scrollTop"] as const) {
      const d = descs[n];
      if (d) Object.defineProperty(Element.prototype, n, d);
    }
    for (const n of ["offsetHeight", "offsetWidth"] as const) {
      const d = descs[n];
      if (d) Object.defineProperty(HTMLElement.prototype, n, d);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>)[n];
    }
    Element.prototype.getBoundingClientRect = protoRect;
  });

  const scroller = (c: HTMLElement): HTMLElement => q(c, "convview-scroll")!;

  it("plain list: the toggle's own place is restored by adjusting scrollTop by what it moved", () => {
    const { container } = render(list([prompt, answer([tool("a.ts")])]));
    scrollTops.set(scroller(container), 1000);
    fireEvent.click(q(container, "convview-fold")!);
    expect(scrollTops.get(scroller(container))).toBe(1000 + SHIFT);
    // Folding back: the chevron was SHIFT lower, the fold line is not.
    fireEvent.click(q(container, "convview-toolfold")!);
    expect(scrollTops.get(scroller(container))).toBe(1000);
  });

  it("a list pinned at its end stays pinned: no delta is applied", () => {
    const { container } = render(list([prompt, answer([tool("a.ts")])]));
    scrollTops.set(scroller(container), 5000 - CLIENT_H);
    fireEvent.click(q(container, "convview-fold")!);
    expect(scrollTops.get(scroller(container))).toBe(5000);
  });

  it("windowed list: the same adjustment", () => {
    const turns: Turn[] = [];
    for (let i = 0; i < WINDOW_BLOCKS + 2; i += 1) {
      turns.push(mkTurn(i * 2, { items: [{ item: "Prose", text: `prompt ${i}` }] }));
      turns.push(mkTurn(i * 2 + 1, { role: "assistant", items: [tool(`t${i}.ts`)] }));
    }
    const { container } = render(list(turns));
    scrollTops.set(scroller(container), 1000);
    const fold = q(container, "convview-fold")!;
    expect(container.querySelectorAll("[data-index]").length).toBeGreaterThan(0);
    fireEvent.click(fold);
    expect(scrollTops.get(scroller(container))).toBe(1000 + SHIFT);
  });
});

describe("only the turn that owns the toggled block re-renders", () => {
  it("opening and folding one block renders that turn only", () => {
    const turns: Turn[] = [];
    for (let i = 0; i < 3; i += 1) {
      turns.push(mkTurn(i * 2, { items: [{ item: "Prose", text: `prompt ${i}` }] }));
      turns.push(mkTurn(i * 2 + 1, { role: "assistant", items: [{ item: "Prose", text: `answer ${i}` }] }));
    }
    const toolTurn = mkTurn(7, { role: "assistant", items: [tool("one.ts")] });
    const all6 = [...turns, mkTurn(6, { items: [{ item: "Prose", text: "prompt 3" }] }), toolTurn];
    const seen: string[] = [];
    convRenderProbe.current = (id) => seen.push(id);
    const { container } = render(list(all6));
    seen.length = 0;
    fireEvent.click(q(container, "convview-fold")!);
    expect(new Set(seen)).toEqual(new Set([toolTurn.id]));
    seen.length = 0;
    fireEvent.click(q(container, "convview-toolfold")!);
    expect(new Set(seen)).toEqual(new Set([toolTurn.id]));
  });
});

describe("phone fold runs", () => {
  const t = answer([tool("a.ts"), tool("b.ts"), tool("c.ts")]);
  const turns = [prompt, t];

  it("a run opens, one member folds individually, and it re-enters a run", () => {
    const { container } = render(list(turns, { phone: true }));
    expect(all(container, "convview-fold")).toHaveLength(1);
    fireEvent.click(all(container, "convview-fold")[0]);
    expect(all(container, "convview-toolline")).toHaveLength(3);
    expect(all(container, "convview-fold")).toHaveLength(0);
    // Fold the middle one: a one-member run between two open lines.
    fireEvent.click(all(container, "convview-toolfold")[1]);
    expect(all(container, "convview-toolline")).toHaveLength(2);
    const runs = all(container, "convview-fold");
    expect(runs).toHaveLength(1);
    expect(runs[0].getAttribute("data-run")).toBe("1");
    expect(runs[0].textContent).toBe("1 tool call");
    expect(runs[0].getAttribute("aria-expanded")).toBe("false");
    // Tapping it opens that member again.
    fireEvent.click(runs[0]);
    expect(all(container, "convview-toolline")).toHaveLength(3);
  });

  it("a keyboard toggle on a run keeps the focus on a toggle of the same block", () => {
    const { container } = render(list(turns, { phone: true }));
    const run = all(container, "convview-fold")[0];
    run.focus();
    fireEvent.click(run);
    expect(document.activeElement).toBe(all(container, "convview-toolfold")[0]);
  });
});
