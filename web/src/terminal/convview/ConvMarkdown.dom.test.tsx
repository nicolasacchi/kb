// @vitest-environment jsdom
// CVLOOK - the Markdown renderer of the Conversation view: every construct, raw HTML as text,
// no network resource, link rules kept, find marks inside nested inline elements, the cap
// and the per-text cache.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import type { ReactElement } from "react";
import type { SessionFileOut } from "../../api/generated/SessionFileOut";
import { ConvHighlightContext, type ConvHighlight } from "./ConvText";
import { __convMarkdownParses, __resetConvMarkdownCache, ConvMarkdown, MD_CAP_CHARS, splitForCap } from "./ConvMarkdown";
import { EMPTY_CTX, type LinkCtx } from "./convLinks";

const KEY = "t-000000000001:0";

function md(text: string, hl: ConvHighlight = { query: "", activeKey: null }, ctx: LinkCtx = EMPTY_CTX): ReactElement {
  return (
    <ConvHighlightContext.Provider value={hl}>
      <ConvMarkdown text={text} ctx={ctx} hitKey={KEY} />
    </ConvHighlightContext.Provider>
  );
}

beforeEach(() => {
  __resetConvMarkdownCache();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("ConvMarkdown constructs", () => {
  it("renders headings, emphasis, strike, rules and inline code", () => {
    const { container } = render(md("# One\n\n## Two\n\n### Three\n\nsome **bold** and *ital* and ~~gone~~ and `code()`\n\n---\n\nend"));
    expect(container.querySelector("h1.kb-cvmd__h--1")?.textContent).toBe("One");
    expect(container.querySelector("h2.kb-cvmd__h--2")?.textContent).toBe("Two");
    expect(container.querySelector("h3.kb-cvmd__h--3")?.textContent).toBe("Three");
    expect(container.querySelector("strong")?.textContent).toBe("bold");
    expect(container.querySelector("em")?.textContent).toBe("ital");
    expect(container.querySelector("del")?.textContent).toBe("gone");
    expect(container.querySelector("code.kb-cvmd__icode")?.textContent).toBe("code()");
    expect(container.querySelector("hr.kb-cvmd__hr")).not.toBeNull();
  });

  it("renders bullet, numbered and task lists", () => {
    const { container } = render(md("- a\n- b\n  - nested\n\n3. three\n4. four\n\n- [x] done\n- [ ] todo"));
    const lists = container.querySelectorAll("ul.kb-cvmd__list");
    expect(lists.length).toBeGreaterThanOrEqual(3);
    expect(container.querySelectorAll("li.kb-cvmd__li").length).toBe(7);
    const ol = container.querySelector("ol.kb-cvmd__list--ol")!;
    expect(ol.getAttribute("start")).toBe("3");
    const boxes = container.querySelectorAll<HTMLInputElement>("input.kb-cvmd__task");
    expect(boxes.length).toBe(2);
    expect(boxes[0].checked).toBe(true);
    expect(boxes[0].disabled).toBe(true);
    expect(boxes[1].checked).toBe(false);
  });

  it("renders a blockquote", () => {
    const { container } = render(md("> quoted words"));
    expect(container.querySelector("blockquote.kb-cvmd__quote")?.textContent).toContain("quoted words");
  });

  it("renders a fenced block in a panel with its language and the raw code", () => {
    const { container } = render(md("```ts\nconst a = 1;\nconst b = 2;\n```"));
    const box = container.querySelector('[data-testid="convmd-codebox"]')!;
    expect(box.querySelector(".kb-cvmd__lang")?.textContent).toBe("ts");
    expect(box.querySelector("pre.kb-cvmd__pre")?.textContent).toBe("const a = 1;\nconst b = 2;");
    expect(box.querySelector('[data-testid="convmd-copy"]')).not.toBeNull();
  });

  it("the Copy control is an icon button with a label that confirms with a brief Copied state", async () => {
    vi.useFakeTimers();
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const { container } = render(md("```sh\necho one\n```"));
    const btn = container.querySelector<HTMLElement>('[data-testid="convmd-copy"]')!;
    expect(btn.getAttribute("aria-label")).toBe("Copy code");
    expect(btn.textContent).toBe("");
    expect(btn.querySelector("svg")).not.toBeNull();
    const status = container.querySelector('[data-testid="convmd-copied"]')!;
    expect(status.getAttribute("role")).toBe("status");
    expect(status.textContent).toBe("");
    await act(async () => {
      fireEvent.click(btn);
      for (let i = 0; i < 12; i += 1) await Promise.resolve();
    });
    expect(status.textContent).toBe("Copied");
    await act(async () => {
      vi.advanceTimersByTime(1600);
    });
    expect(status.textContent).toBe("");
    vi.useRealTimers();
  });

  it("a refused clipboard shows no Copied", async () => {
    const writeText = vi.fn(async () => {
      throw new Error("denied");
    });
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const { container } = render(md("```sh\necho one\n```"));
    await act(async () => {
      fireEvent.click(container.querySelector('[data-testid="convmd-copy"]')!);
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(container.querySelector('[data-testid="convmd-copied"]')?.textContent).toBe("");
  });

  it("the fenced block's Copy button copies the raw code", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const { container } = render(md("```sh\necho one\necho two\n```"));
    await act(async () => {
      fireEvent.click(container.querySelector('[data-testid="convmd-copy"]')!);
    });
    expect(writeText).toHaveBeenCalledWith("echo one\necho two");
  });

  it("renders a GFM table in a scroll wrapper with alignment", () => {
    const { container } = render(md("| name | n |\n| :--- | ---: |\n| a | 1 |\n| b | 22 |"));
    const wrap = container.querySelector(".kb-cvmd__tablewrap")!;
    expect(wrap.querySelector("table.kb-cvmd__table")).not.toBeNull();
    expect(wrap.querySelectorAll("th").length).toBe(2);
    expect(wrap.querySelectorAll("td").length).toBe(4);
    const right = wrap.querySelectorAll<HTMLElement>("th")[1];
    expect(right.style.textAlign).toBe("right");
  });

  it("an unaligned column is explicitly left aligned; an aligned one keeps its alignment", () => {
    const plain = render(md("| a | b |\n| - | - |\n| 1 | 2 |"));
    for (const c of plain.container.querySelectorAll<HTMLElement>("th, td")) expect(c.style.textAlign).toBe("left");
    plain.unmount();
    const mixed = render(md("| a | b | c |\n| - | :-: | --: |\n| 1 | 2 | 3 |"));
    const cells = [...mixed.container.querySelectorAll<HTMLElement>("td")].map((c) => c.style.textAlign);
    expect(cells).toEqual(["left", "center", "right"]);
  });

  it("colours a diff fence with +/-/@@ lines", () => {
    const { container } = render(md("```diff\n@@ -1 +1 @@\n-old\n+new\n```"));
    expect(container.querySelector(".kb-cvdiff__l--hunk")?.textContent).toBe("@@ -1 +1 @@");
    expect(container.querySelector(".kb-cvdiff__l--del")?.textContent).toBe("-old");
    expect(container.querySelector(".kb-cvdiff__l--add")?.textContent).toBe("+new");
  });
});

describe("ConvMarkdown safety", () => {
  it("shows raw HTML as text and creates no such elements", () => {
    const { container } = render(md("before <script>window.__pwn = 1</script> after\n\n<b onclick=\"x()\">bold?</b>"));
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("b")).toBeNull();
    expect(container.textContent).toContain("<script>");
    expect(container.textContent).toContain("<b onclick");
    expect((window as unknown as { __pwn?: number }).__pwn).toBeUndefined();
  });

  it("renders an image as its alt text and requests nothing", () => {
    const fetchSpy = vi.fn();
    vi.stubGlobal("fetch", fetchSpy);
    const made: string[] = [];
    const real = document.createElement.bind(document);
    vi.spyOn(document, "createElement").mockImplementation(((tag: string, opts?: ElementCreationOptions) => {
      made.push(tag.toLowerCase());
      return real(tag, opts);
    }) as typeof document.createElement);
    const { container } = render(md("![a diagram](https://evil.example/x.png)"));
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("[image: a diagram]");
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(made).not.toContain("img");
  });

  it("source never uses an inner-HTML sink or a raw-HTML plugin", () => {
    const sources = import.meta.glob("./*.{ts,tsx,css}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
    const names = Object.keys(sources).filter((n) => !/\.test\./.test(n));
    expect(names.length).toBeGreaterThan(10);
    for (const n of names) {
      expect(sources[n].includes("dangerouslySetInnerHTML"), n).toBe(false);
      expect(sources[n].includes("rehype-raw"), n).toBe(false);
    }
  });
});

describe("ConvMarkdown links", () => {
  it("keeps the anchor rules: safe href, rel, the real href as title; an unsafe href is plain text", () => {
    const { container } = render(md("see [the docs](https://example.org/d) and [bad](javascript:alert(1))"));
    const a = container.querySelector("a")!;
    expect(a.getAttribute("href")).toBe("https://example.org/d");
    expect(a.getAttribute("rel")).toBe("noopener noreferrer");
    expect(a.getAttribute("title")).toBe("https://example.org/d");
    expect(container.querySelectorAll("a").length).toBe(1);
    expect(container.textContent).toContain("bad");
    expect(container.textContent).not.toContain("javascript");
  });

  it("shows the host after a label that is not the url, and nothing when it is", () => {
    const { container } = render(md("[docs](https://example.org/path) and https://other.example/x and [https://third.example/y](https://third.example/y)"));
    const anchors = container.querySelectorAll("a");
    expect(anchors.length).toBe(3);
    expect(anchors[0].textContent).toBe("docs (example.org)");
    expect(anchors[0].querySelector(".kb-convview__linkhost")?.textContent).toBe(" (example.org)");
    expect(anchors[1].querySelector(".kb-convview__linkhost")).toBeNull();
    expect(anchors[2].querySelector(".kb-convview__linkhost")).toBeNull();
  });

  it("a label that names another site cannot hide the real target", () => {
    const { container } = render(md("[bank.example.com](https://evil.example/login)"));
    const a = container.querySelector("a")!;
    expect(a.getAttribute("title")).toBe("https://evil.example/login");
    expect(a.querySelector(".kb-convview__linkhost")?.textContent).toBe(" (evil.example)");
  });

  it("the host suffix is not a find leaf: marks and the lead mark are unchanged", () => {
    const { container } = render(md("[docs example](https://example.org/path)", { query: "example", activeKey: KEY }));
    const marks = container.querySelectorAll("a mark");
    expect(marks.length).toBe(1);
    expect(container.querySelectorAll('mark[data-active="true"]').length).toBe(1);
  });

  it("an autolinked url is an anchor, and a link label is never linkified again", () => {
    const { container } = render(md("go to https://example.org/x now\n\n[https://example.org/y](https://example.org/y)"));
    const anchors = container.querySelectorAll("a");
    expect(anchors.length).toBe(2);
    expect(container.querySelector("a a")).toBeNull();
  });

  it("a file path in prose becomes a chip when the session touched it", () => {
    const f: SessionFileOut = { path: "src/lib/parser.ts", basename: "parser.ts", action: "edit", in_corpus: false, via_subagent: false };
    const ctx: LinkCtx = { files: new Map([[f.path, f]]), commits: new Set(), commitSubjects: new Map() };
    const { container } = render(md("I changed src/lib/parser.ts today", undefined, ctx));
    const chip = container.querySelector("button.kb-convview__chip");
    expect(chip?.textContent).toBe("src/lib/parser.ts");
  });
});

describe("ConvMarkdown reference kinds", () => {
  it("a session id and a dispatch id in prose are links", () => {
    const id = "0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";
    const ctx: LinkCtx = { ...EMPTY_CTX, sid: "11111111-2222-3333-4444-555555555555", dispatch: { enabled: true } };
    const { container } = render(md(`see ${id} and d-5 now.`, undefined, ctx));
    expect(container.querySelector(`a[data-kind="session"]`)?.textContent).toBe(id);
    expect(container.querySelector(`a[data-kind="dispatch"]`)?.textContent).toBe("d-5");
    expect(container.querySelectorAll("a[data-kind]").length).toBe(2);
  });
});

describe("ConvMarkdown find marks", () => {
  const hl: ConvHighlight = { query: "quokka", activeKey: KEY };

  it("marks inside bold, inline code, list items and table cells; only the first is active", () => {
    const text = "plain quokka\n\n**bold quokka**\n\n`code quokka`\n\n- item quokka\n\n| h |\n| - |\n| cell quokka |";
    const { container } = render(md(text, hl));
    const marks = container.querySelectorAll("mark");
    expect(marks.length).toBe(5);
    expect(container.querySelector("strong mark")).not.toBeNull();
    expect(container.querySelector("code mark")).not.toBeNull();
    expect(container.querySelector("li mark")).not.toBeNull();
    expect(container.querySelector("td mark")).not.toBeNull();
    const active = container.querySelectorAll('mark[data-active="true"]');
    expect(active.length).toBe(1);
    expect(active[0].closest("p")?.textContent).toBe("plain quokka");
  });

  it("marks inside a fenced block and a link label", () => {
    const { container } = render(md("[quokka link](https://example.org)\n\n```\nquokka()\n```", hl));
    expect(container.querySelector("a mark")).not.toBeNull();
    expect(container.querySelector("pre mark")).not.toBeNull();
    expect(container.querySelectorAll('mark[data-active="true"]').length).toBe(1);
  });

  it("another key marks but leads nothing; a changed query does not re-parse", () => {
    const first = render(md("a **quokka**", { query: "quokka", activeKey: "other" }));
    expect(first.container.querySelectorAll("mark").length).toBe(1);
    expect(first.container.querySelector('mark[data-active="true"]')).toBeNull();
    const parses = __convMarkdownParses();
    first.rerender(md("a **quokka**", { query: "quok", activeKey: KEY }));
    expect(__convMarkdownParses()).toBe(parses);
    expect(first.container.querySelector('mark[data-active="true"]')).not.toBeNull();
  });
});

describe("ConvMarkdown performance", () => {
  it("the same text twice parses once", () => {
    const a = render(md("# same\n\ntext"));
    a.unmount();
    render(md("# same\n\ntext"));
    expect(__convMarkdownParses()).toBe(1);
  });

  it("a find step parses no mounted answer again, however many there are", () => {
    // More answers than the shared cache keeps.
    const texts = Array.from({ length: 250 }, (_, i) => `answer ${i} with a **quokka**`);
    const all = (hl: ConvHighlight): ReactElement => (
      <ConvHighlightContext.Provider value={hl}>
        {texts.map((t, i) => (
          <ConvMarkdown key={i} text={t} ctx={EMPTY_CTX} hitKey={`k:${i}`} />
        ))}
      </ConvHighlightContext.Provider>
    );
    const { container, rerender } = render(all({ query: "", activeKey: null }));
    expect(__convMarkdownParses()).toBe(250);
    rerender(all({ query: "quokka", activeKey: "k:3" }));
    rerender(all({ query: "quokka", activeKey: "k:4" }));
    expect(__convMarkdownParses()).toBe(250);
    expect(container.querySelectorAll("mark")).toHaveLength(250);
    expect(container.querySelectorAll('mark[data-active="true"]')).toHaveLength(1);
  });

  it("an answer over the cap renders the head as Markdown and the rest as plain text with a note", () => {
    const line = "line of **prose** that repeats\n";
    const big = line.repeat(Math.ceil(30_000 / line.length));
    expect(big.length).toBeGreaterThan(MD_CAP_CHARS);
    const { container } = render(md(big));
    const note = container.querySelector('[data-testid="convmd-capnote"]')!;
    expect(note.textContent).toContain("20,000");
    const rest = container.querySelector(".kb-cvmd__rest")!;
    expect(rest.textContent!.length).toBeGreaterThan(0);
    expect(rest.textContent).toContain("**prose**");
    const head = splitForCap(big);
    expect(head.head.length).toBeLessThanOrEqual(MD_CAP_CHARS);
    expect(head.head + head.rest).toBe(big);
  });

  it("a short answer has no cap note", () => {
    const { container } = render(md("short"));
    expect(container.querySelector('[data-testid="convmd-capnote"]')).toBeNull();
  });
});

describe("ConvMarkdown keyboard stops", () => {
  const observers: Array<() => void> = [];
  let overflowing = false;

  beforeEach(() => {
    overflowing = false;
    observers.length = 0;
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(cb: () => void) {
          observers.push(cb);
        }
        observe(): void {}
        disconnect(): void {}
      },
    );
    Object.defineProperty(HTMLElement.prototype, "scrollWidth", { configurable: true, get: () => (overflowing ? 900 : 100) });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 300 });
  });

  afterEach(() => {
    delete (HTMLElement.prototype as unknown as Record<string, unknown>).scrollWidth;
    delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
  });

  const TEXT = "```sh\necho one\n```\n\n| a | b |\n| - | - |\n| 1 | 2 |";

  it("a block that does not overflow is no Tab stop", () => {
    const { container } = render(md(TEXT));
    expect(container.querySelector(".kb-cvmd__pre")?.hasAttribute("tabindex")).toBe(false);
    expect(container.querySelector(".kb-cvmd__tablewrap")?.hasAttribute("tabindex")).toBe(false);
  });

  it("a block that overflows sideways is a Tab stop, and it follows a later resize", () => {
    const { container } = render(md(TEXT));
    overflowing = true;
    act(() => observers.forEach((cb) => cb()));
    expect(container.querySelector(".kb-cvmd__pre")?.getAttribute("tabindex")).toBe("0");
    expect(container.querySelector(".kb-cvmd__tablewrap")?.getAttribute("tabindex")).toBe("0");
    overflowing = false;
    act(() => observers.forEach((cb) => cb()));
    expect(container.querySelector(".kb-cvmd__pre")?.hasAttribute("tabindex")).toBe(false);
  });

  it("a block that overflows at mount is a Tab stop at once", () => {
    overflowing = true;
    const { container } = render(md(TEXT));
    expect(container.querySelector(".kb-cvmd__pre")?.getAttribute("tabindex")).toBe("0");
  });

  it("keys from a focused scrolling block reach the view root (Escape closes, / engages find)", () => {
    overflowing = true;
    const seen: string[] = [];
    const { container } = render(
      <div data-kb-convview="" onKeyDown={(e) => seen.push(e.key)}>
        {md(TEXT)}
      </div>,
    );
    const pre = container.querySelector<HTMLElement>(".kb-cvmd__pre")!;
    pre.focus();
    expect(document.activeElement).toBe(pre);
    fireEvent.keyDown(pre, { key: "/" });
    fireEvent.keyDown(pre, { key: "Escape" });
    expect(seen).toEqual(["/", "Escape"]);
    expect((pre as HTMLElement).tagName).toBe("PRE");
  });
});
