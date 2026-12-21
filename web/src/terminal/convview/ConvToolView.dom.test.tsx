// @vitest-environment jsdom
// TOOLVIEW - the typed view bodies: a diff's hunks and captions, a todo list's states and groups,
// a delegation's one line; every string is a text node.

import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import type { ToolView } from "../../api/generated/ToolView";
import { ConvHighlightContext } from "./ConvText";
import { ConvToolView, durationText, hunkText, toolDiffChars } from "./ConvToolView";
import { EMPTY_CTX } from "./convLinks";

type DiffV = Extract<ToolView, { view: "diff" }>;
type TodoV = Extract<ToolView, { view: "todo" }>;
type DelegateV = Extract<ToolView, { view: "delegate" }>;

const diff = (over: Partial<DiffV> = {}): DiffV => ({
  view: "diff",
  path: "src/app.ts",
  hunks: [{ old_start: 3, new_start: 5, lines: [" keep", "-old line", "+new line"] }],
  added: 1,
  removed: 1,
  synthesized: false,
  truncated: false,
  ...over,
});

const todo = (over: Partial<TodoV> = {}): TodoV => ({
  view: "todo",
  items: [
    { text: "Write the parser", state: "done", group: null },
    { text: "Wire the route", state: "active", group: null },
    { text: "Document it", state: "pending", group: null },
  ],
  truncated: false,
  ...over,
});

const delegate = (over: Partial<DelegateV> = {}): DelegateV => ({
  view: "delegate",
  agent_id: "a-1",
  agent_type: "explorer",
  status: "completed",
  tool_calls: 4,
  tokens: 12_400,
  duration_ms: 125_000,
  background: true,
  ...over,
});

const body = (view: ToolView) => render(<ConvToolView view={view} ctx={EMPTY_CTX} hitKey="t-1:0" />).container;
const texts = (c: Element, sel: string): string[] => [...c.querySelectorAll(sel)].map((e) => e.textContent ?? "");
const notes = (c: Element): string[] => texts(c, '[data-testid="convtool-note"]');

afterEach(cleanup);

describe("a diff view", () => {
  it("draws the path and one coloured hunk under a header with both start numbers", () => {
    const c = body(diff());
    const root = c.querySelector('[data-testid="convtool-view"]')!;
    expect(root.getAttribute("data-view")).toBe("diff");
    expect(c.querySelector('[data-testid="convtool-path"]')?.textContent).toBe("src/app.ts");
    const pre = c.querySelector('[data-testid="convtool-diff"]')!;
    expect(pre.tagName).toBe("PRE");
    expect(pre.textContent).toBe("@@ -3 +5 @@\n keep\n-old line\n+new line");
    expect(pre.querySelector(".kb-cvdiff__l--hunk")?.textContent).toBe("@@ -3 +5 @@");
    expect(pre.querySelector(".kb-cvdiff__l--ctx")?.textContent).toBe(" keep");
    expect(pre.querySelector(".kb-cvdiff__l--del")?.textContent).toBe("-old line");
    expect(pre.querySelector(".kb-cvdiff__l--add")?.textContent).toBe("+new line");
    expect(notes(c)).toEqual([]);
  });

  it("leaves the unknown side out of a header, and writes none when neither start is known", () => {
    const c = body(
      diff({
        hunks: [
          { old_start: null, new_start: 7, lines: ["+a"] },
          { old_start: 4, new_start: null, lines: ["-b"] },
          { old_start: null, new_start: null, lines: [" c", "+d"] },
        ],
      }),
    );
    expect(texts(c, ".kb-cvdiff__l--hunk")).toEqual(["@@ +7 @@", "@@ -4 @@"]);
    expect(texts(c, '[data-testid="convtool-hunk"]')).toEqual(["@@ +7 @@\n+a", "@@ -4 @@\n-b", " c\n+d"]);
  });

  it("a synthesized diff has no header and says where it came from", () => {
    const c = body(
      diff({
        synthesized: true,
        hunks: [
          { old_start: null, new_start: null, lines: ["-before", "+after"] },
          { old_start: null, new_start: null, lines: ["-two", "+2"] },
        ],
      }),
    );
    expect(c.querySelector(".kb-cvdiff__l--hunk")).toBeNull();
    expect(texts(c, '[data-testid="convtool-hunk"]')).toEqual(["-before\n+after", "-two\n+2"]);
    expect(notes(c)).toEqual(["From the call's arguments"]);
  });

  it("a cut diff says so, and a null path draws no path line", () => {
    const c = body(diff({ truncated: true, path: null }));
    expect(notes(c)).toEqual(["Diff cut to 200 lines"]);
    expect(c.querySelector('[data-testid="convtool-path"]')).toBeNull();
    cleanup();
    expect(notes(body(diff({ truncated: true, synthesized: true })))).toEqual(["From the call's arguments", "Diff cut to 200 lines"]);
  });

  it("every line is text: markup in a line shows literally and creates no element", () => {
    const c = body(
      diff({ hunks: [{ old_start: 1, new_start: 1, lines: ["+<script>alert(1)</script>", " <b>bold</b>", "-<img src=x onerror=alert(1)>"] }] }),
    );
    expect(c.querySelector("script")).toBeNull();
    expect(c.querySelector("b")).toBeNull();
    expect(c.querySelector("img")).toBeNull();
    expect(c.querySelector(".kb-cvdiff__l--add")?.textContent).toBe("+<script>alert(1)</script>");
    expect(c.querySelector(".kb-cvdiff__l--ctx")?.textContent).toBe(" <b>bold</b>");
    expect(c.querySelector(".kb-cvdiff__l--del")?.textContent).toBe("-<img src=x onerror=alert(1)>");
  });

  it("the find marks show in the lines, and only the view's own key lights one of them", () => {
    const marked = (activeKey: string | null) =>
      render(
        <ConvHighlightContext.Provider value={{ query: "line", activeKey }}>
          <ConvToolView view={diff()} ctx={EMPTY_CTX} hitKey="t-1:0" />
        </ConvHighlightContext.Provider>,
      ).container;
    const quiet = marked("t-1:0");
    expect(texts(quiet, '[data-testid="convtool-diff"] mark.kb-convview__mark')).toEqual(["line", "line"]);
    expect(quiet.querySelector('mark[data-active="true"]')).toBeNull();
    cleanup();
    const lit = marked("t-1:0:v");
    const active = lit.querySelectorAll('mark[data-active="true"]');
    expect(active).toHaveLength(1);
    expect(active[0].closest(".kb-cvdiff__l")?.textContent).toBe("-old line");
  });

  it("measures its text for the auto-open rule", () => {
    const v = diff();
    expect(hunkText(v.hunks[0], false)).toBe("@@ -3 +5 @@\n keep\n-old line\n+new line");
    expect(hunkText(v.hunks[0], true)).toBe(" keep\n-old line\n+new line");
    expect(toolDiffChars(v)).toBe(hunkText(v.hunks[0], false).length + 1);
    expect(toolDiffChars(diff({ synthesized: true }))).toBe(hunkText(v.hunks[0], true).length + 1);
  });
});

describe("a todo view", () => {
  it("lists every item with a read-only state mark, in order and ungrouped", () => {
    const c = body(todo());
    expect(c.querySelector('[data-testid="convtool-view"]')?.getAttribute("data-view")).toBe("todo");
    const rows = [...c.querySelectorAll('[data-testid="convtool-todo"]')];
    expect(rows.map((r) => r.getAttribute("data-state"))).toEqual(["done", "active", "pending"]);
    expect(rows.map((r) => r.querySelector(".kb-cvtv__todotext")?.textContent)).toEqual(["Write the parser", "Wire the route", "Document it"]);
    expect(rows.map((r) => r.querySelector(".kb-cvtv__mark")?.getAttribute("aria-label"))).toEqual(["done", "in progress", "pending"]);
    expect(c.querySelector("input, button")).toBeNull();
    expect(c.querySelectorAll('[data-testid="convtool-group"]')).toHaveLength(1);
    expect(c.querySelector('[data-testid="convtool-grouphead"]')).toBeNull();
    expect(notes(c)).toEqual([]);
  });

  it("groups under each distinct group in first-seen order, the unnamed items under no heading", () => {
    const c = body(
      todo({
        items: [
          { text: "Compile", state: "done", group: "Build" },
          { text: "Run the suite", state: "active", group: "Verify" },
          { text: "Link", state: "pending", group: "Build" },
          { text: "Tidy up", state: "pending", group: null },
        ],
      }),
    );
    const groups = [...c.querySelectorAll('[data-testid="convtool-group"]')];
    expect(groups.map((g) => g.querySelector('[data-testid="convtool-grouphead"]')?.textContent ?? null)).toEqual(["Build", "Verify", null]);
    expect(groups.map((g) => texts(g, ".kb-cvtv__todotext"))).toEqual([["Compile", "Link"], ["Run the suite"], ["Tidy up"]]);
  });

  it("a cut list says so, and an item's markup stays text", () => {
    const c = body(todo({ truncated: true, items: [{ text: "<script>alert(1)</script>", state: "pending", group: null }] }));
    expect(notes(c)).toEqual(["List cut to 100 items"]);
    expect(c.querySelector("script")).toBeNull();
    expect(c.querySelector(".kb-cvtv__todotext")?.textContent).toBe("<script>alert(1)</script>");
  });

  it("an empty list draws nothing", () => {
    expect(body(todo({ items: [] })).childElementCount).toBe(0);
  });
});

describe("a delegate view", () => {
  it("is one line of what is known", () => {
    const c = body(delegate());
    expect(c.querySelector('[data-testid="convtool-view"]')?.getAttribute("data-view")).toBe("delegate");
    expect(c.querySelector('[data-testid="convtool-delegate"]')?.textContent).toBe(
      "explorer \u00b7 completed \u00b7 4 tool calls \u00b7 12k tokens \u00b7 2 min \u00b7 background",
    );
  });

  it("leaves the unknown out, and draws nothing when nothing is known", () => {
    const some = body(delegate({ agent_type: null, status: "running", tool_calls: 1, tokens: 640, duration_ms: null, background: false }));
    expect(some.querySelector('[data-testid="convtool-delegate"]')?.textContent).toBe("running \u00b7 1 tool call \u00b7 640 tokens");
    cleanup();
    const none = body(delegate({ agent_type: null, status: null, tool_calls: null, tokens: null, duration_ms: null, background: false }));
    expect(none.childElementCount).toBe(0);
  });
});

describe("a shell view", () => {
  it("has no body: the command is the line and the output is the result", () => {
    const c = body({ view: "shell", command: "make check", exit: 2, interrupted: false, background: false });
    expect(c.childElementCount).toBe(0);
  });
});

describe("durationText", () => {
  it("reads as milliseconds, seconds, minutes or hours", () => {
    expect(durationText(400)).toBe("400 ms");
    expect(durationText(42_000)).toBe("42 s");
    expect(durationText(125_000)).toBe("2 min");
    expect(durationText(7_200_000)).toBe("2 h");
    expect(durationText(-1)).toBeNull();
    expect(durationText(Number.NaN)).toBeNull();
  });
});
