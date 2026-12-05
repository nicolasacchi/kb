// @vitest-environment jsdom
// CVLOOK - the Markdown renderer of the Conversation view: every construct, raw HTML as text,
// no network resource, link rules kept, find marks inside nested inline elements, the cap
// and the per-text cache.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import type { ReactElement } from "react";
import type { SessionFileOut } from "../../api/generated/SessionFileOut";
import { ConvHighlightContext, LINK_TOOLTIP, type ConvHighlight } from "./ConvText";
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

  it("source never uses dangerouslySetInnerHTML or rehype-raw", () => {
    const fs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: string): string; readdirSync(p: string): string[] } } }).process.getBuiltinModule("node:fs");
    const dir = decodeURIComponent(new URL("./", import.meta.url).pathname);
    for (const f of fs.readdirSync(dir).filter((n) => /\.(tsx?|css)$/.test(n) && !/\.test\./.test(n))) {
      const src = fs.readFileSync(dir + f, "utf8");
      expect(src.includes("dangerouslySetInnerHTML"), f).toBe(false);
      expect(src.includes("rehype-raw"), f).toBe(false);
    }
  });
});

describe("ConvMarkdown links", () => {
  it("keeps the anchor rules: safe href, rel, tooltip; an unsafe href is plain text", () => {
    const { container } = render(md("see [the docs](https://example.org/d) and [bad](javascript:alert(1))"));
    const a = container.querySelector("a")!;
    expect(a.getAttribute("href")).toBe("https://example.org/d");
    expect(a.getAttribute("rel")).toBe("noopener noreferrer");
    expect(a.getAttribute("title")).toBe(LINK_TOOLTIP);
    expect(a.textContent).toBe("the docs");
    expect(container.querySelectorAll("a").length).toBe(1);
    expect(container.textContent).toContain("bad");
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
