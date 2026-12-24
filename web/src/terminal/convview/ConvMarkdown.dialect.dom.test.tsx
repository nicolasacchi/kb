// @vitest-environment jsdom
// CVRICH1 - omp's Markdown dialect in the Conversation view: directive blocks (folds, callouts,
// tabs, columns, cards, steps, stats, tree) with their remembered state and the find's hold on
// them, figure fences, lazy math, and the plain answer that must render as it always did.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import type { ReactElement } from "react";
import { __resetConvDirectiveState } from "./ConvDirective";
import { ConvHighlightContext, type ConvHighlight } from "./ConvText";
import { __convMarkdownParses, __resetConvMarkdownCache, ConvMarkdown } from "./ConvMarkdown";
import { ConvRunContext, type ConvRunResult, type ConvRunValue } from "./ConvRun";
import { EMPTY_CTX } from "./convLinks";
import { __setMathKit, ensureMath } from "./mdMath";
import type * as MdMath from "./mdMath";

// The chunk loader is stubbed so a test decides when the kit arrives (through `__setMathKit`).
vi.mock("./mdMath", async (importOriginal) => ({ ...(await importOriginal<typeof MdMath>()), ensureMath: vi.fn() }));

const KEY = "t-000000000001:0";
const NO_FIND: ConvHighlight = { query: "", activeKey: null };

function md(text: string, hl: ConvHighlight = NO_FIND, hitKey: string = KEY): ReactElement {
  return (
    <ConvHighlightContext.Provider value={hl}>
      <div className="kb-convview">
        <ConvMarkdown text={text} ctx={EMPTY_CTX} hitKey={hitKey} />
      </div>
    </ConvHighlightContext.Provider>
  );
}

const find = (query: string): ConvHighlight => ({ query, activeKey: KEY });
const one = <T extends HTMLElement = HTMLElement>(root: ParentNode, id: string): T | null => root.querySelector<T>(`[data-testid="${id}"]`);

beforeEach(() => {
  __resetConvMarkdownCache();
  __resetConvDirectiveState();
  __setMathKit(null);
  vi.mocked(ensureMath).mockClear();
});

afterEach(() => {
  cleanup();
});

describe("a fold", () => {
  const TEXT = "before\n\n:::details Build log\nhidden **body** text\n:::\n\nafter";

  it("is closed by default and opens on click", () => {
    const { container } = render(md(TEXT));
    const summary = one(container, "convmd-summary")!;
    expect(summary.tagName).toBe("BUTTON");
    expect(summary.textContent).toBe("Build log");
    expect(summary.getAttribute("aria-expanded")).toBe("false");
    expect(container.textContent).not.toContain("hidden");
    fireEvent.click(summary);
    expect(summary.getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelector(".kb-cvmd__detailsbody strong")?.textContent).toBe("body");
    fireEvent.click(summary);
    expect(summary.getAttribute("aria-expanded")).toBe("false");
    expect(container.textContent).not.toContain("hidden");
  });

  it("without a title reads Details", () => {
    const { container } = render(md(":::fold\nx\n:::"));
    expect(one(container, "convmd-summary")?.textContent).toBe("Details");
  });

  it("stays open after an unmount and a remount with the same key, and while the text grows", () => {
    const first = render(md(TEXT));
    fireEvent.click(one(first.container, "convmd-summary")!);
    first.unmount();
    const again = render(md(TEXT));
    expect(one(again.container, "convmd-summary")?.getAttribute("aria-expanded")).toBe("true");
    expect(again.container.textContent).toContain("hidden");
    again.rerender(md(`${TEXT}\n\nand a later line`));
    expect(one(again.container, "convmd-summary")?.getAttribute("aria-expanded")).toBe("true");
    expect(again.container.textContent).toContain("and a later line");
  });

  it("is remembered per answer: the same text under another key starts closed", () => {
    const first = render(md(TEXT));
    fireEvent.click(one(first.container, "convmd-summary")!);
    first.unmount();
    const other = render(md(TEXT, NO_FIND, "t-000000000002:0"));
    expect(one(other.container, "convmd-summary")?.getAttribute("aria-expanded")).toBe("false");
  });

  it("the find's lead inside a closed fold shows it open, held, and gives it back afterwards", () => {
    const { container, rerender } = render(md(TEXT, find("hidden")));
    const summary = one(container, "convmd-summary")!;
    expect(summary.getAttribute("aria-expanded")).toBe("true");
    expect(summary.getAttribute("aria-disabled")).toBe("true");
    expect(summary.getAttribute("title")).toBe("Held open by find");
    expect(container.querySelector('.kb-cvmd__detailsbody mark[data-active="true"]')?.textContent).toBe("hidden");
    // A click while held changes nothing, now or later.
    fireEvent.click(summary);
    expect(summary.getAttribute("aria-expanded")).toBe("true");
    rerender(md(TEXT));
    expect(summary.getAttribute("aria-expanded")).toBe("false");
    expect(summary.hasAttribute("aria-disabled")).toBe(false);
    expect(summary.hasAttribute("title")).toBe(false);
    expect(container.textContent).not.toContain("hidden");
  });

  it("a lead outside the body leaves the fold closed: an earlier hit, or one in its own summary", () => {
    const earlier = render(md("hidden intro\n\n:::details Log\nhidden body\n:::", find("hidden")));
    expect(one(earlier.container, "convmd-summary")?.getAttribute("aria-expanded")).toBe("false");
    earlier.unmount();
    const titled = render(md(TEXT, find("Build")));
    const summary = one(titled.container, "convmd-summary")!;
    expect(summary.getAttribute("aria-expanded")).toBe("false");
    expect(summary.querySelector('mark[data-active="true"]')?.textContent).toBe("Build");
  });

  it("an unclosed fold (a streamed answer cut mid-block) holds the rest of the text", () => {
    const { container } = render(md("intro\n\n:::details Log\nstill arriving"));
    fireEvent.click(one(container, "convmd-summary")!);
    expect(container.querySelector(".kb-cvmd__detailsbody")?.textContent).toBe("still arriving");
  });
});

describe("tabs", () => {
  const TEXT = ":::tabs\n:::tab Alpha\nfirst pane\n:::\n:::tab\nsecond pane\n:::\n:::tab Gamma\nthird pane\n:::\n:::";
  const tabsOf = (root: ParentNode): HTMLElement[] => [...root.querySelectorAll<HTMLElement>('[role="tab"]')];
  const selected = (root: ParentNode): boolean[] => tabsOf(root).map((t) => t.getAttribute("aria-selected") === "true");
  const panel = (root: ParentNode): string => root.querySelector('[role="tabpanel"]')?.textContent ?? "";

  it("shows one tab strip, the first pane selected, and only that pane's body", () => {
    const { container } = render(md(TEXT));
    expect(container.querySelector('[role="tablist"]')).not.toBeNull();
    expect(tabsOf(container).map((t) => t.textContent)).toEqual(["Alpha", "Tab 2", "Gamma"]);
    expect(selected(container)).toEqual([true, false, false]);
    expect(tabsOf(container).map((t) => t.tabIndex)).toEqual([0, -1, -1]);
    expect(panel(container)).toBe("first pane");
    expect(container.textContent).not.toContain("second pane");
  });

  it("switches by click", () => {
    const { container } = render(md(TEXT));
    fireEvent.click(tabsOf(container)[1]);
    expect(selected(container)).toEqual([false, true, false]);
    expect(panel(container)).toBe("second pane");
    expect(container.querySelector('[role="tabpanel"]')?.getAttribute("aria-labelledby")).toBe(tabsOf(container)[1].id);
  });

  it("Left, Right, Home and End move the selection and the focus, wrapping at the ends", () => {
    const { container } = render(md(TEXT));
    const tabs = tabsOf(container);
    fireEvent.keyDown(tabs[0], { key: "ArrowRight" });
    expect(selected(container)).toEqual([false, true, false]);
    expect(document.activeElement).toBe(tabs[1]);
    fireEvent.keyDown(tabs[1], { key: "End" });
    expect(selected(container)).toEqual([false, false, true]);
    expect(panel(container)).toBe("third pane");
    fireEvent.keyDown(tabs[2], { key: "ArrowRight" });
    expect(selected(container)).toEqual([true, false, false]);
    fireEvent.keyDown(tabs[0], { key: "ArrowLeft" });
    expect(selected(container)).toEqual([false, false, true]);
    expect(document.activeElement).toBe(tabs[2]);
    fireEvent.keyDown(tabs[2], { key: "Home" });
    expect(selected(container)).toEqual([true, false, false]);
    expect(tabs.map((t) => t.tabIndex)).toEqual([0, -1, -1]);
  });

  it("the tab strip keeps its keys from the list behind it", () => {
    const seen: string[] = [];
    const { container } = render(<div onKeyDown={(e) => seen.push(e.key)}>{md(TEXT)}</div>);
    const first = tabsOf(container)[0];
    fireEvent.keyDown(first, { key: "End" });
    fireEvent.keyDown(first, { key: "Escape" });
    expect(seen).toEqual(["Escape"]);
  });

  it("keeps the selected tab after an unmount and a remount", () => {
    const first = render(md(TEXT));
    fireEvent.click(tabsOf(first.container)[2]);
    first.unmount();
    const again = render(md(TEXT));
    expect(selected(again.container)).toEqual([false, false, true]);
    expect(panel(again.container)).toBe("third pane");
  });

  it("the find's lead inside an unselected tab shows that tab, held, and gives the choice back afterwards", () => {
    const { container, rerender } = render(md(TEXT, find("third")));
    expect(selected(container)).toEqual([false, false, true]);
    expect(container.querySelector('[role="tabpanel"] mark[data-active="true"]')?.textContent).toBe("third");
    expect(tabsOf(container).every((t) => t.getAttribute("aria-disabled") === "true")).toBe(true);
    fireEvent.click(tabsOf(container)[1]);
    expect(selected(container)).toEqual([false, false, true]);
    rerender(md(TEXT));
    expect(selected(container)).toEqual([true, false, false]);
    expect(tabsOf(container).some((t) => t.hasAttribute("aria-disabled"))).toBe(false);
  });

  it("tab blocks one after another are one group without a wrapper", () => {
    const { container } = render(md(":::tab One\na\n:::\n\n:::tab Two\nb\n:::"));
    expect(container.querySelectorAll('[role="tablist"]').length).toBe(1);
    expect(tabsOf(container).map((t) => t.textContent)).toEqual(["One", "Two"]);
  });
});

describe("callouts", () => {
  it("both syntaxes render the same box", () => {
    const directive = render(md(":::warning Breaking change\nRead **this** first.\n:::"));
    const quote = render(md("> [!WARNING] Breaking change\n> Read **this** first."));
    const a = one(directive.container, "convmd-callout")!;
    const b = one(quote.container, "convmd-callout")!;
    expect(a.getAttribute("data-kind")).toBe("warning");
    expect(a.querySelector(".kb-cvmd__callout-title")?.textContent).toBe("Breaking change");
    expect(a.querySelector("strong")?.textContent).toBe("this");
    expect(a.textContent).toBe("Breaking changeRead this first.");
    expect(b.outerHTML).toBe(a.outerHTML);
    expect(quote.container.querySelector("blockquote")).toBeNull();
    expect(quote.container.textContent).not.toContain("[!WARNING]");
  });

  it("without a title the first line is the kind's label, aliases included", () => {
    const label = (text: string): Array<string | null | undefined> => {
      const { container } = render(md(text));
      const box = one(container, "convmd-callout");
      return [box?.getAttribute("data-kind"), box?.querySelector(".kb-cvmd__callout-title")?.textContent];
    };
    expect(label(":::tip\nbody\n:::")).toEqual(["tip", "Tip"]);
    expect(label("> [!tip]\n> body")).toEqual(["tip", "Tip"]);
    expect(label(":::danger\nbody\n:::")).toEqual(["caution", "Caution"]);
    expect(label("> [!Info]\n> body")).toEqual(["note", "Note"]);
    expect(label(":::insight\nbody\n:::")).toEqual(["insight", "Insight"]);
    expect(label(":::important\nbody\n:::")).toEqual(["important", "Important"]);
  });

  it("a quote with an unknown marker, and a plain quote, stay quotes", () => {
    const { container } = render(md("> [!bogus] words\n\n> plain quote"));
    expect(one(container, "convmd-callout")).toBeNull();
    expect(container.querySelectorAll("blockquote.kb-cvmd__quote").length).toBe(2);
    expect(container.textContent).toContain("[!bogus] words");
  });

  it("the find marks a callout's title and body", () => {
    const { container } = render(md(":::note Read quokka\nthe quokka body\n:::", find("quokka")));
    expect(container.querySelectorAll("mark").length).toBe(2);
    expect(container.querySelector('.kb-cvmd__callout-title mark[data-active="true"]')).not.toBeNull();
    expect(container.querySelectorAll('mark[data-active="true"]').length).toBe(1);
  });
});

describe("columns and cards", () => {
  it("columns sit side by side, each with its optional title", () => {
    const { container } = render(md(":::columns\n:::column Left\nleft text\n:::\n:::column\nright text\n:::\n:::"));
    const cols = [...one(container, "convmd-columns")!.querySelectorAll(".kb-cvmd__column")];
    expect(cols.length).toBe(2);
    expect(cols[0].querySelector(".kb-cvmd__panetitle")?.textContent).toBe("Left");
    expect(cols[0].textContent).toBe("Leftleft text");
    expect(cols[1].querySelector(".kb-cvmd__panetitle")).toBeNull();
    expect(cols[1].textContent).toBe("right text");
  });

  it("cards are a grid of titled boxes", () => {
    const { container } = render(md(":::cards\n:::card One\nfirst\n:::\n:::card Two\nsecond\n:::\n:::"));
    const cards = [...one(container, "convmd-cards")!.querySelectorAll(".kb-cvmd__card")];
    expect(cards.map((c) => c.querySelector(".kb-cvmd__panetitle")?.textContent)).toEqual(["One", "Two"]);
    expect(cards.map((c) => c.textContent)).toEqual(["Onefirst", "Twosecond"]);
  });
});

describe("steps, stats and tree", () => {
  it("steps: every item carries its state and its text without the mark", () => {
    const { container } = render(md(":::steps\n- \u2713 Build the thing\n- \u2717 Run the tests\n- \u25cb Ship it\n:::"));
    const steps = [...one(container, "convmd-steps")!.querySelectorAll(".kb-cvmd__step")];
    expect(steps.map((s) => s.getAttribute("data-state"))).toEqual(["done", "failed", "pending"]);
    expect(steps.map((s) => s.querySelector(".kb-cvmd__stepbody")?.textContent)).toEqual(["Build the thing", "Run the tests", "Ship it"]);
    expect(steps.map((s) => s.querySelector('[role="img"]')?.getAttribute("aria-label"))).toEqual(["Done", "Failed", "Pending"]);
    expect(one(container, "convmd-steps")!.querySelector("ul")).toBeNull();
  });

  it("steps: a list that is not all state marks stays ordinary Markdown", () => {
    const { container } = render(md(":::steps\n- \u2713 Done one\n- plain item\n:::"));
    const box = one(container, "convmd-steps")!;
    expect(box.querySelector(".kb-cvmd__step")).toBeNull();
    expect([...box.querySelectorAll("li.kb-cvmd__li")].map((li) => li.textContent)).toEqual(["\u2713 Done one", "plain item"]);
  });

  it("stats: every item is a tile with its value and label; a before and after value shows both", () => {
    const { container } = render(md(":::stats\n- 42 \u00b7 tests passed\n- 3.2s \u2192 1.1s \u00b7 build time\n:::"));
    const tiles = [...one(container, "convmd-stats")!.querySelectorAll(".kb-cvmd__stat")];
    expect(tiles.map((t) => t.querySelector(".kb-cvmd__statval")?.textContent)).toEqual(["42", "3.2s \u2192 1.1s"]);
    expect(tiles.map((t) => t.querySelector(".kb-cvmd__statlabel")?.textContent)).toEqual(["tests passed", "build time"]);
    expect(tiles[1].querySelector(".kb-cvmd__statwas")?.textContent).toBe("3.2s");
    expect(tiles[0].querySelector(".kb-cvmd__statwas")).toBeNull();
  });

  it("stats: a list that does not read value and label stays ordinary Markdown", () => {
    const { container } = render(md(":::stats\n- 42 \u00b7 tests passed\n- no separator here\n:::"));
    const box = one(container, "convmd-stats")!;
    expect(box.querySelector(".kb-cvmd__stat")).toBeNull();
    expect(box.querySelectorAll("li.kb-cvmd__li").length).toBe(2);
  });

  it("tree: the nested list keeps its structure inside the tree wrapper", () => {
    const { container } = render(md(":::tree\n- src/\n  - a.ts\n  - b.ts\n:::"));
    const box = one(container, "convmd-tree")!;
    expect(box.classList.contains("kb-cvmd__special--tree")).toBe(true);
    expect(box.querySelectorAll("ul ul > li").length).toBe(2);
  });

  it("the find marks a step's text", () => {
    const { container } = render(md(":::steps\n- \u2713 Build the quokka\n:::", find("quokka")));
    expect(container.querySelector('.kb-cvmd__stepbody mark[data-active="true"]')?.textContent).toBe("quokka");
  });
});

describe("figures", () => {
  const SVG = '```svg\n<svg viewBox="0 0 10 10"><circle r="4"/></svg>\n```';

  it("a mermaid fence is a figure, not a code panel", () => {
    const { container } = render(md("```mermaid\ngraph TD; A-->B\n```"));
    expect(one(container, "convfig")?.getAttribute("data-kind")).toBe("mermaid");
    expect(one(container, "convmd-codebox")).toBeNull();
  });

  it("an svg fence is drawn as an image", () => {
    const { container } = render(md(SVG));
    expect(one(container, "convfig")?.getAttribute("data-kind")).toBe("svg");
    expect(one(container, "convfig-img")).not.toBeNull();
    expect(container.querySelector("pre")).toBeNull();
  });

  it("a find hit in the source shows the source with its marks", () => {
    const { container } = render(md(SVG, find("circle")));
    expect(one(container, "convfig-img")).toBeNull();
    expect(container.querySelector('pre.kb-cvmd__pre mark[data-active="true"]')?.textContent).toBe("circle");
  });

  it("any other fence is the code panel it was", () => {
    const { container } = render(md("```ts\nconst a = 1;\n```"));
    expect(one(container, "convfig")).toBeNull();
    expect(one(container, "convmd-codebox")?.querySelector(".kb-cvmd__lang")?.textContent).toBe("ts");
  });
});

describe("math", () => {
  // `./mdMathKit` is the lazy chunk: it is loaded with `import()` here as in the app, so no file
  // of this folder ever names it in a static import (the build's main-chunk check greps for that).
  const TEXT = "alpha $x^2$ omega, and $HOME stays";

  it("without the kit the TeX is literal text, and the kit is asked for", () => {
    const { container } = render(md(TEXT));
    expect(container.querySelector(".katex")).toBeNull();
    expect(container.textContent).toBe(TEXT);
    expect(ensureMath).toHaveBeenCalled();
  });

  it("renders once the kit arrives; a lone dollar stays text", async () => {
    const { container } = render(md(TEXT));
    const kit = (await import("./mdMathKit")).kit;
    act(() => __setMathKit(kit));
    expect(container.querySelector(".katex")).not.toBeNull();
    expect(container.textContent).toContain("alpha ");
    expect(container.textContent).toContain(" omega, and $HOME stays");
    expect(container.textContent).not.toContain("$x^2$");
    // The first load of the kit is slow on a busy machine.
  }, 30_000);

  it("creates no find leaf inside rendered math", async () => {
    const { container, rerender } = render(md(TEXT, find("x^2")));
    // Literal text is marked like any other.
    expect(container.querySelectorAll("mark").length).toBe(1);
    const kit = (await import("./mdMathKit")).kit;
    act(() => __setMathKit(kit));
    expect(container.querySelector(".katex")).not.toBeNull();
    expect(container.querySelectorAll("mark").length).toBe(0);
    rerender(md(TEXT, find("omega")));
    expect(container.querySelectorAll("mark").length).toBe(1);
    expect(container.querySelector(".katex mark")).toBeNull();
  });

  it("a text with no math candidate never asks for the kit", () => {
    render(md("plain words and `code`"));
    expect(ensureMath).not.toHaveBeenCalled();
  });
});

describe("the fast path", () => {
  it("a plain answer is the same tree as before: its blocks are direct children, nothing is wrapped", () => {
    const { container } = render(md("# Title\n\nplain **bold** words\n\n- item\n\n> quoted"));
    const root = one(container, "convmd")!;
    expect([...root.children].map((c) => c.tagName)).toEqual(["H1", "P", "UL", "BLOCKQUOTE"]);
    expect(root.querySelector("div")).toBeNull();
    expect(ensureMath).not.toHaveBeenCalled();
  });

  it("a colon line that is no directive stays text", () => {
    const { container } = render(md(":::spoiler\nstill text\n:::"));
    const root = one(container, "convmd")!;
    expect([...root.children].map((c) => c.tagName)).toEqual(["P"]);
    expect(root.textContent).toContain(":::spoiler");
  });

  it("a text with directives still counts one parse, and a second render of it none", () => {
    const text = "intro\n\n:::note\nbody\n:::\n\n:::details More\nfolded\n:::\n\noutro";
    const first = render(md(text));
    first.unmount();
    render(md(text));
    expect(__convMarkdownParses()).toBe(1);
  });

  it("colon lines inside a code fence are code", () => {
    const { container } = render(md("```\n:::note\nnot a callout\n:::\n```"));
    expect(one(container, "convmd-callout")).toBeNull();
    expect(container.querySelector("pre.kb-cvmd__pre")?.textContent).toBe(":::note\nnot a callout\n:::");
  });
});

// RUN - the code panel only; the button's behaviour is pinned in ConvRun.dom.test.tsx.
describe("a shell fence and Run", () => {
  const BASH = "```bash\nnpm test\n```";
  const boxes = (root: ParentNode): HTMLElement[] => [...root.querySelectorAll<HTMLElement>('[data-testid="convmd-codebox"]')];

  it("without a run context the panel is the plain code panel", () => {
    const { container } = render(md(BASH));
    expect(one(container, "convmd-run")).toBeNull();
    expect(one(container, "convmd-run-status")).toBeNull();
    const [box] = boxes(container);
    expect(box.hasAttribute("data-run")).toBe(false);
    expect([...box.children].map((c) => c.tagName)).toEqual(["DIV", "PRE"]);
    expect([...box.querySelector(".kb-cvmd__codehead")!.children].map((c) => c.className)).toEqual(["kb-cvmd__lang", "kb-cvmd__copywrap"]);
  });

  it("inside a ready context a bash fence has Run and a python fence has not", () => {
    const value: ConvRunValue = { state: "ready", run: () => Promise.resolve<ConvRunResult>({ ok: true }) };
    const { container } = render(<ConvRunContext.Provider value={value}>{md(`${BASH}\n\n\`\`\`python\nprint(1)\n\`\`\``)}</ConvRunContext.Provider>);
    const [bash, python] = boxes(container);
    expect(bash.querySelector(".kb-cvmd__lang")?.textContent).toBe("bash");
    expect(one(bash, "convmd-run")?.textContent).toBe("Run");
    expect(one(bash, "convmd-run-status")?.textContent).toBe("");
    expect(python.querySelector(".kb-cvmd__lang")?.textContent).toBe("python");
    expect(one(python, "convmd-run")).toBeNull();
    expect(container.querySelectorAll('[data-testid="convmd-run"]').length).toBe(1);
  });
});
