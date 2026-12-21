// @vitest-environment jsdom
// CVRICH1 - the desktop work fold and the thinking row. A run of folded tool calls, shell commands and
// thoughts is ONE "Worked" row across assistant turns; the row opens and folds the run in place; prose,
// an open item and the find's active hit split it; a run of one stays its ordinary fold line. Thinking
// with text is a row of its own kind, folded by default.

import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import type { ReactElement } from "react";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { ConvPhoneContext } from "./ConvIcon";
import { ConvHighlightContext, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvViewList } from "./ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns, type KindStates } from "./convKinds";
import { EMPTY_CTX } from "./convLinks";
import { mkTurn } from "./convTurnsFixture.testutil";

const tool = (headline: string, name = "Read", isError = false): Item =>
  ({
    item: "ToolCall",
    name,
    kind: name === "Bash" ? "shell" : "other",
    headline,
    input_view: { kind: "Small", pretty: "" },
    result: { preview: isError ? "boom" : "ok", is_error: isError, raw: "" },
    unpaired: false,
    path_for_link: null,
  }) as Item;
const think = (text: string | null, len = text?.length ?? 0): Item => ({ item: "Thinking", empty: text === null, len, text });
const prose = (text: string): Item => ({ item: "Prose", text });
const asst = (ordinal: number, items: Item[]): Turn => mkTurn(ordinal, { role: "assistant", items });

const prompt = mkTurn(0, { items: [prose("ship it")] });
// One agentic run: three assistant turns of work (five steps, one failed), the answer in the last.
const t1 = asst(1, [think("Plan the change.\nRead first."), tool("a.ts")]);
const t2 = asst(2, [tool("ls -la", "Bash"), { item: "TimeGap", secs: 600 }, tool("b.ts", "Edit", true)]);
const t3 = asst(3, [think("Now answer."), prose("all done")]);
const session = [prompt, t1, t2, t3];

interface Opts {
  states?: KindStates;
  hl?: ConvHighlight;
  phone?: boolean;
  foldWork?: boolean;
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
          {...(o.foldWork === undefined ? {} : { foldWork: o.foldWork })}
        />
      </ConvHighlightContext.Provider>
    </ConvPhoneContext.Provider>
  );
}

const q = (c: HTMLElement, id: string): HTMLElement | null => c.querySelector(`[data-testid="${id}"]`);
const all = (c: HTMLElement, id: string): HTMLElement[] => Array.from(c.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`));
const shownTurns = (c: HTMLElement): Array<string | null> => all(c, "convview-turn").map((t) => t.getAttribute("data-turn"));
const foldTexts = (c: HTMLElement): Array<string | null | undefined> => all(c, "convview-fold").map((f) => f.querySelector(".kb-convview__fold-text")?.textContent);

afterEach(cleanup);

describe("a folded work run", () => {
  it("is one Worked row and the answer: no step rows, no time gap, and no head for a turn that is all run", () => {
    const { container } = render(list(session));
    const rows = all(container, "convview-work");
    expect(rows).toHaveLength(1);
    expect(rows[0].getAttribute("aria-expanded")).toBe("false");
    expect(all(container, "convview-fold")).toHaveLength(0);
    expect(all(container, "convview-toolline")).toHaveLength(0);
    expect(q(container, "convview-gap")).toBeNull();
    expect(container.textContent).toContain("all done");
    expect(container.textContent).not.toContain("a.ts");
    // The middle turn is wholly inside the run: it has no element at all, so no time and no copy button.
    expect(shownTurns(container)).toEqual([prompt.id, t1.id, t3.id]);
    expect(all(container, "convview-copy-answer")).toHaveLength(2);
    // The row stands where the run starts: in the first turn, before anything else of the run.
    expect(rows[0].closest("[data-turn]")?.getAttribute("data-turn")).toBe(t1.id);
  });

  it("says how many steps, of which kinds, and how many failed", () => {
    const { container } = render(list(session));
    const row = q(container, "convview-work")!;
    expect(row.textContent).toBe("Worked 5 steps 2 tool calls, 1 shell command, 2 thoughts 1 failed");
    expect(row.querySelector(".kb-convview__work-failed")?.textContent).toBe("1 failed");
    cleanup();
    // Nothing failed: no failed count. One kind only: that kind alone.
    const clean = render(list([prompt, asst(1, [tool("a.ts"), tool("b.ts")]), asst(2, [prose("ok")])]));
    const cleanRow = q(clean.container, "convview-work")!;
    expect(cleanRow.textContent).toBe("Worked 2 steps 2 tool calls");
    expect(cleanRow.querySelector(".kb-convview__work-failed")).toBeNull();
  });

  it("a run of one is not grouped: it is its ordinary fold line", () => {
    const { container } = render(list([prompt, asst(1, [tool("only.ts")]), asst(2, [prose("ok"), think("One thought.")])]));
    expect(q(container, "convview-work")).toBeNull();
    expect(foldTexts(container)).toEqual(["only.ts", "One thought."]);
    expect(shownTurns(container)).toHaveLength(3);
  });

  it("prose in the middle makes two runs", () => {
    const a = asst(1, [tool("a.ts"), tool("b.ts")]);
    const mid = asst(2, [prose("half way")]);
    const b = asst(3, [tool("c.ts"), tool("d.ts"), tool("e.ts")]);
    const { container } = render(list([prompt, a, mid, b]));
    expect(all(container, "convview-work").map((r) => r.textContent)).toEqual(["Worked 2 steps 2 tool calls", "Worked 3 steps 3 tool calls"]);
    expect(shownTurns(container)).toEqual([prompt.id, a.id, mid.id, b.id]);
    expect(container.textContent).toContain("half way");
  });

  it("a kind that is open by its chip is not part of a run and splits it", () => {
    const { container } = render(list(session, { states: { ...DEFAULT_KIND_STATES, shell: "open" } }));
    // thought + tool call | the open shell command | failed tool call + thought
    expect(all(container, "convview-work").map((r) => r.textContent)).toEqual([
      "Worked 2 steps 1 tool call, 1 thought",
      "Worked 2 steps 1 tool call, 1 thought 1 failed",
    ]);
    expect(all(container, "convview-toolline")).toHaveLength(1);
    expect(q(container, "convview-toolline")!.textContent).toContain("ls -la");
    // The shell command's turn shows again, with the time gap that follows the open command.
    expect(shownTurns(container)).toEqual([prompt.id, t1.id, t2.id, t3.id]);
    expect(all(container, "convview-gap")).toHaveLength(1);
  });

  it("the find's active hit shows its own row and splits the run around itself", () => {
    const r = render(list(session, { hl: { query: "a.ts", activeKey: `${t1.id}:1` } }));
    // Before the hit: one thought, a run of one, so its fold line. After it: three steps.
    expect(foldTexts(r.container)).toEqual(["Plan the change."]);
    expect(all(r.container, "convview-toolline")).toHaveLength(1);
    expect(q(r.container, "convview-toolline")!.textContent).toContain("a.ts");
    expect(q(r.container, "convview-toolfold")!.getAttribute("aria-disabled")).toBe("true");
    expect(all(r.container, "convview-work").map((w) => w.textContent)).toEqual(["Worked 3 steps 1 tool call, 1 shell command, 1 thought 1 failed"]);
    // The hit moves on: one run again.
    r.rerender(list(session, { hl: { query: "a.ts", activeKey: null } }));
    expect(all(r.container, "convview-work")).toHaveLength(1);
    expect(q(r.container, "convview-work")!.textContent).toContain("5 steps");
    expect(all(r.container, "convview-toolline")).toHaveLength(0);
  });
});

describe("opening and folding a run", () => {
  it("open: the row stays as a header, every step is its own fold line, the turn heads and the time gap are back; fold: gone again", () => {
    const { container } = render(list(session));
    const row = q(container, "convview-work")!;
    for (let round = 0; round < 2; round += 1) {
      fireEvent.click(row);
      expect(q(container, "convview-work")).toBe(row);
      expect(row.getAttribute("aria-expanded")).toBe("true");
      expect(row.textContent).toContain("Worked 5 steps");
      expect(foldTexts(container)).toEqual(["Plan the change.", "a.ts", "ls -la", "b.ts", "Now answer."]);
      expect(shownTurns(container)).toEqual([prompt.id, t1.id, t2.id, t3.id]);
      expect(all(container, "convview-copy-answer")).toHaveLength(3);
      expect(q(container, "convview-gap")?.textContent).toBe("10 min later");
      // The header comes first in its turn, before the first step.
      expect(row.nextElementSibling).toBe(all(container, "convview-fold")[0]);
      fireEvent.click(row);
      expect(row.getAttribute("aria-expanded")).toBe("false");
      expect(all(container, "convview-fold")).toHaveLength(0);
      expect(shownTurns(container)).toEqual([prompt.id, t1.id, t3.id]);
      expect(q(container, "convview-gap")).toBeNull();
    }
  });

  it("a step opened inside an opened run opens alone: the steps after it stay as they are, under the same header", () => {
    const { container } = render(list(session));
    fireEvent.click(q(container, "convview-work")!);
    // The first step, then one in the middle.
    fireEvent.click(all(container, "convview-fold")[0]);
    expect(all(container, "convview-work")).toHaveLength(1);
    expect(foldTexts(container)).toEqual(["a.ts", "ls -la", "b.ts", "Now answer."]);
    fireEvent.click(all(container, "convview-fold")[1]);
    expect(all(container, "convview-work")).toHaveLength(1);
    expect(q(container, "convview-work")!.getAttribute("aria-expanded")).toBe("true");
    expect(foldTexts(container)).toEqual(["a.ts", "b.ts", "Now answer."]);
    expect(q(container, "convview-toolline")!.textContent).toContain("ls -la");
  });

  it("an item the operator left open breaks the run once the run is folded again", () => {
    const { container } = render(list(session));
    fireEvent.click(q(container, "convview-work")!);
    fireEvent.click(all(container, "convview-fold")[2]);
    expect(q(container, "convview-toolline")!.textContent).toContain("ls -la");
    fireEvent.click(q(container, "convview-work")!);
    // The open shell command stands between two runs of two.
    expect(all(container, "convview-work").map((r) => r.getAttribute("aria-expanded"))).toEqual(["false", "false"]);
    expect(all(container, "convview-work").map((r) => r.textContent)).toEqual([
      "Worked 2 steps 1 tool call, 1 thought",
      "Worked 2 steps 1 tool call, 1 thought 1 failed",
    ]);
    expect(all(container, "convview-toolline")).toHaveLength(1);
    // Folding that command puts it back into one run.
    fireEvent.click(q(container, "convview-toolfold")!);
    expect(all(container, "convview-work")).toHaveLength(1);
    expect(q(container, "convview-work")!.textContent).toContain("5 steps");
  });

  it("a kind chip flip leaves an opened run open", () => {
    const r = render(list(session));
    fireEvent.click(q(r.container, "convview-work")!);
    r.rerender(list(session, { states: { ...DEFAULT_KIND_STATES, tools: "open" } }));
    expect(all(r.container, "convview-toolline")).toHaveLength(2);
    r.rerender(list(session));
    const row = q(r.container, "convview-work")!;
    expect(row.getAttribute("aria-expanded")).toBe("true");
    expect(all(r.container, "convview-fold")).toHaveLength(5);
  });

  it("a run that grows at its end keeps its open state", () => {
    const r = render(list(session.slice(0, 3)));
    fireEvent.click(q(r.container, "convview-work")!);
    expect(q(r.container, "convview-work")!.textContent).toContain("4 steps");
    // The live tail appends another step, then the answer arrives.
    r.rerender(list(session));
    const row = q(r.container, "convview-work")!;
    expect(row.getAttribute("aria-expanded")).toBe("true");
    expect(row.textContent).toContain("5 steps");
    expect(all(r.container, "convview-fold")).toHaveLength(5);
  });

  it("the keyboard stays on the row across the toggle, both ways; a mouse click never takes the focus", () => {
    const { container } = render(list(session));
    const row = q(container, "convview-work")!;
    row.focus();
    fireEvent.click(row);
    expect(document.activeElement).toBe(q(container, "convview-work"));
    expect(q(container, "convview-work")!.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(q(container, "convview-work")!);
    expect(document.activeElement).toBe(q(container, "convview-work"));
    expect(q(container, "convview-work")!.getAttribute("aria-expanded")).toBe("false");
    const outside = document.createElement("input");
    document.body.appendChild(outside);
    outside.focus();
    expect(fireEvent.mouseDown(row)).toBe(false);
    fireEvent.click(row);
    expect(document.activeElement).toBe(outside);
    outside.remove();
  });

  it("a step folded back into a folded run hands the keyboard to the run's row", () => {
    const states = { ...DEFAULT_KIND_STATES, shell: "open" } as KindStates;
    const { container } = render(list([prompt, asst(1, [tool("a.ts"), tool("b.ts"), tool("ls", "Bash")]), asst(2, [prose("ok")])], { states }));
    const chev = q(container, "convview-toolfold")!;
    chev.focus();
    fireEvent.click(chev);
    const row = q(container, "convview-work")!;
    expect(row.textContent).toContain("3 steps");
    expect(document.activeElement).toBe(row);
  });
});

describe("foldWork off, and the phone", () => {
  it("off: one fold line per step, every turn head and the time gap, no Worked row", () => {
    const { container } = render(list(session, { foldWork: false }));
    expect(q(container, "convview-work")).toBeNull();
    expect(foldTexts(container)).toEqual(["Plan the change.", "a.ts", "ls -la", "b.ts", "Now answer."]);
    expect(shownTurns(container)).toEqual([prompt.id, t1.id, t2.id, t3.id]);
    expect(all(container, "convview-gap")).toHaveLength(1);
  });

  it("the phone keeps its own per-turn runs whatever the preference says", () => {
    for (const foldWork of [true, false]) {
      const { container } = render(list(session, { phone: true, foldWork }));
      expect(q(container, "convview-work")).toBeNull();
      expect(shownTurns(container)).toEqual([prompt.id, t1.id, t2.id, t3.id]);
      expect(all(container, "convview-fold").map((f) => f.textContent)).toEqual(["2 items", "1 shell command", "1 tool call", "1 thought"]);
      cleanup();
    }
  });
});

describe("a run toggle does not move what the operator is looking at", () => {
  const CLIENT_H = 500;
  const SCROLL_H = 5000;
  const SHIFT = 23;
  const scrollTops = new WeakMap<Element, number>();
  const isScroller = (e: Element): boolean => e.getAttribute("data-testid") === "convview-scroll";
  const protoRect = Element.prototype.getBoundingClientRect;
  const descs = {
    clientHeight: Object.getOwnPropertyDescriptor(Element.prototype, "clientHeight"),
    scrollHeight: Object.getOwnPropertyDescriptor(Element.prototype, "scrollHeight"),
    scrollTop: Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop"),
  };
  const rect = (top: number, h: number): DOMRect => ({ top, bottom: top + h, left: 0, right: 300, width: 300, height: h, x: 0, y: top, toJSON: () => ({}) });

  beforeEach(() => {
    const def = (name: keyof typeof descs, get: (e: Element) => number, set?: (e: Element, v: number) => void): void => {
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
    def("scrollTop", (e) => scrollTops.get(e) ?? 0, (e, v) => scrollTops.set(e, v));
    Element.prototype.getBoundingClientRect = function (this: Element): DOMRect {
      if (isScroller(this)) return rect(0, CLIENT_H);
      // The run's row: once the run is open the layout above it has pushed it SHIFT px down.
      if (this.getAttribute("data-testid") === "convview-work") {
        const opened = this.getAttribute("aria-expanded") === "true";
        return rect(100 + (opened ? SHIFT : 0) - (scrollTops.get(this.closest('[data-testid="convview-scroll"]') as Element) ?? 0), 20);
      }
      return protoRect.call(this);
    };
  });

  afterEach(() => {
    for (const [name, d] of Object.entries(descs)) {
      if (d) Object.defineProperty(Element.prototype, name, d);
      else delete (Element.prototype as unknown as Record<string, unknown>)[name];
    }
    Element.prototype.getBoundingClientRect = protoRect;
  });

  const scroller = (c: HTMLElement): HTMLElement => q(c, "convview-scroll")!;

  it("the row keeps its place in the scroller, opening and folding", () => {
    const { container } = render(list(session));
    scrollTops.set(scroller(container), 1000);
    fireEvent.click(q(container, "convview-work")!);
    expect(scrollTops.get(scroller(container))).toBe(1000 + SHIFT);
    fireEvent.click(q(container, "convview-work")!);
    expect(scrollTops.get(scroller(container))).toBe(1000);
  });

  it("a list pinned at its end stays pinned", () => {
    const { container } = render(list(session));
    scrollTops.set(scroller(container), SCROLL_H - CLIENT_H);
    fireEvent.click(q(container, "convview-work")!);
    expect(scrollTops.get(scroller(container))).toBe(SCROLL_H);
  });
});

describe("the thinking row", () => {
  const thought = asst(1, [think("\n  Weigh **both** plans.\n\nThe second is safer.", 1234), prose("go with the second")]);
  const turns = [prompt, thought];
  const KEY = `${thought.id}:0`;

  it("is folded by default: its first non-empty line and the recorded length", () => {
    const { container } = render(list(turns));
    const fold = q(container, "convview-fold")!;
    expect(fold.getAttribute("data-kb-kind")).toBe("thinking");
    expect(fold.querySelector(".kb-convview__fold-text")?.textContent).toBe("Weigh **both** plans.");
    expect(fold.querySelector(".kb-convview__fold-chars")?.textContent).toBe("1234 chars");
    expect(container.textContent).not.toContain("The second is safer.");
  });

  it("opens as quiet Markdown from its fold line and folds again from its chevron", () => {
    const { container } = render(list(turns));
    fireEvent.click(q(container, "convview-fold")!);
    const item = container.querySelector<HTMLElement>('[data-testid="convview-item"][data-kb-kind="thinking"]')!;
    expect(item.classList.contains("kb-convview__item--thinking")).toBe(true);
    expect(item.querySelector("strong")?.textContent).toBe("both");
    expect(item.textContent).toContain("The second is safer.");
    expect(q(container, "convview-fold")).toBeNull();
    const chev = q(container, "convview-itemfold")!;
    expect(chev.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(chev);
    expect(container.querySelector('[data-testid="convview-item"][data-kb-kind="thinking"]')).toBeNull();
    expect(all(container, "convview-fold")).toHaveLength(1);
  });

  it("with the Thinking chip open it is open like prose: no fold line and no chevron", () => {
    const { container } = render(list(turns, { states: { ...DEFAULT_KIND_STATES, thinking: "open" } }));
    expect(q(container, "convview-fold")).toBeNull();
    expect(q(container, "convview-itemfold")).toBeNull();
    expect(container.querySelector('[data-kb-kind="thinking"] strong')?.textContent).toBe("both");
  });

  it("the find's active hit holds it open; released, it folds", () => {
    const r = render(list(turns, { hl: { query: "safer", activeKey: KEY } }));
    expect(q(r.container, "convview-fold")).toBeNull();
    expect(r.container.querySelector('[data-kb-kind="thinking"]')?.textContent).toContain("The second is safer.");
    expect(q(r.container, "convview-itemfold")!.getAttribute("aria-disabled")).toBe("true");
    r.rerender(list(turns));
    expect(all(r.container, "convview-fold")).toHaveLength(1);
  });

  it("an empty (redacted) thinking block is no row at all", () => {
    const redacted = asst(1, [{ item: "Thinking", empty: true, len: 900, text: null }, prose("answer")]);
    const { container } = render(list([prompt, redacted]));
    expect(q(container, "convview-fold")).toBeNull();
    expect(container.querySelector('[data-kb-kind="thinking"]')).toBeNull();
    expect(all(container, "convview-item")).toHaveLength(2);
  });
});
