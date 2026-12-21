// @vitest-environment jsdom
// CVLOOK - the one-line tool call: outcome dot, name, headline, expandable result, diff colouring.

import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { ConvPhoneContext } from "./ConvIcon";
import { ConvFullContext, ConvToolLine, sizeBadge, toolStatus, type ToolItem } from "./ConvToolLine";
import { EMPTY_CTX } from "./convLinks";

const call = (over: Partial<ToolItem> = {}): ToolItem => ({
  item: "ToolCall",
  name: "Bash",
  kind: "shell",
  headline: "ls -la",
  input_view: { kind: "Small", pretty: "" },
  result: { preview: "3 files", is_error: false, raw: "a\nb\nc" },
  unpaired: false,
  path_for_link: null,
  ...over,
});

const line = (c: ToolItem) => render(<ConvToolLine item={c} ctx={EMPTY_CTX} hitKey="t-1:0" />).container;

afterEach(cleanup);

describe("toolStatus", () => {
  it("ok, err and unknown", () => {
    expect(toolStatus(call())).toBe("ok");
    expect(toolStatus(call({ result: { preview: "boom", is_error: true, raw: "" } }))).toBe("err");
    expect(toolStatus(call({ result: null }))).toBe("unk");
    expect(toolStatus(call({ unpaired: true }))).toBe("unk");
  });
});

describe("ConvToolLine", () => {
  it("shows ONE line with the name bold, the headline dim and a status dot class", () => {
    const c = line(call());
    const l = c.querySelector('[data-testid="convview-toolline"]')!;
    expect(l.className).toContain("kb-cvtool--ok");
    expect(l.getAttribute("data-status")).toBe("ok");
    expect(l.querySelector(".kb-cvtool__name")?.textContent).toBe("Bash");
    expect(l.querySelector(".kb-cvtool__args")?.textContent).toBe("ls -la");
    expect(l.querySelector(".kb-cvtool__dot")?.getAttribute("aria-label")).toBe("succeeded");
  });

  it("a failed call is red and an unpaired one is dim", () => {
    const failed = line(call({ result: { preview: "exit 1", is_error: true, raw: "oops" } }));
    expect(failed.querySelector('[data-testid="convview-toolline"]')?.className).toContain("kb-cvtool--err");
    expect(failed.querySelector(".kb-cvtool__result--err")?.textContent).toBe("exit 1");
    cleanup();
    const unk = line(call({ result: null, unpaired: true }));
    expect(unk.querySelector('[data-testid="convview-toolline"]')?.className).toContain("kb-cvtool--unk");
    expect(unk.querySelector(".kb-cvtool__result")).toBeNull();
  });

  it("the preview shows under the line and the full result expands to a bounded pre", () => {
    const c = line(call());
    expect(c.querySelector(".kb-cvtool__result")?.textContent).toBe("3 files");
    expect(c.querySelector('[data-testid="convview-raw"]')).toBeNull();
    fireEvent.click(c.querySelector('[data-testid="convview-show-full"]')!);
    const pre = c.querySelector('[data-testid="convview-raw"]')!;
    expect(pre.tagName).toBe("PRE");
    expect(pre.textContent).toBe("a\nb\nc");
  });

  it("a failed result's full text is red", () => {
    const c = line(call({ result: { preview: "x", is_error: true, raw: "stderr text" } }));
    fireEvent.click(c.querySelector('[data-testid="convview-show-full"]')!);
    expect(c.querySelector('[data-testid="convview-raw"]')?.className).toContain("kb-convview__raw--err");
  });

  it("a diff result opens by itself with +/-/@@ colouring and keeps its text", () => {
    const raw = "--- a/f.ts\n+++ b/f.ts\n@@ -1 +1 @@\n-old line\n+new line\n kept";
    const c = line(call({ name: "Edit", kind: "file", headline: "f.ts", result: { preview: "edited", is_error: false, raw } }));
    const pre = c.querySelector('[data-testid="convview-raw"]')!;
    expect(pre.textContent).toBe(raw);
    expect(pre.querySelector(".kb-cvdiff__l--add")?.textContent).toBe("+new line");
    expect(pre.querySelector(".kb-cvdiff__l--del")?.textContent).toBe("-old line");
    expect(pre.querySelector(".kb-cvdiff__l--hunk")?.textContent).toBe("@@ -1 +1 @@");
  });

  it("non-diff output is not coloured", () => {
    const c = line(call());
    fireEvent.click(c.querySelector('[data-testid="convview-show-full"]')!);
    expect(c.querySelector(".kb-cvdiff__l")).toBeNull();
  });
});

describe("the disclosure", () => {
  it("is one unit with the tool line and its summary, and toggles aria-expanded and its label", () => {
    const c = line(call());
    const unit = c.querySelector('[data-testid="convview-toolunit"]')!;
    const btn = unit.querySelector<HTMLElement>('[data-testid="convview-show-full"]')!;
    expect(unit.querySelector('[data-testid="convview-toolline"]')).not.toBeNull();
    expect(unit.querySelector(".kb-cvtool__result")?.textContent).toBe("3 files");
    expect(btn.getAttribute("aria-expanded")).toBe("false");
    expect(btn.textContent).toBe("Show full result");
    expect(btn.querySelector("svg.kb-convview__disc-chev")).not.toBeNull();
    fireEvent.click(btn);
    expect(btn.getAttribute("aria-expanded")).toBe("true");
    expect(btn.textContent).toBe("Hide full result");
    // The panel sits in the same wrapper, under the disclosure.
    const panel = unit.querySelector('[data-testid="convview-raw"]')!;
    expect(panel.closest(".kb-convview__rawwrap")).toBe(btn.closest(".kb-convview__rawwrap"));
    fireEvent.click(btn);
    expect(btn.getAttribute("aria-expanded")).toBe("false");
    expect(unit.querySelector('[data-testid="convview-raw"]')).toBeNull();
  });
});

const phoneLine = (c: ToolItem) =>
  render(
    <ConvPhoneContext.Provider value>
      <ConvToolLine item={c} ctx={EMPTY_CTX} hitKey="t-1:0" />
    </ConvPhoneContext.Provider>,
  ).container;

describe("ConvToolLine on the phone", () => {
  it("a known tool gets a leading 14 px icon in place of the dot, keeping its status label", () => {
    for (const name of ["Read", "Edit", "Write", "Bash", "Grep", "Glob", "WebFetch", "WebSearch"]) {
      const c = phoneLine(call({ name }));
      const lead = c.querySelector(".kb-cvtool__dot")!;
      expect(lead.classList.contains("kb-cvtool__dot--icon"), name).toBe(true);
      expect(lead.querySelector("svg"), name).not.toBeNull();
      expect(lead.querySelector("svg")?.getAttribute("width")).toBe("14");
      expect(lead.getAttribute("aria-label")).toBe("succeeded");
      cleanup();
    }
    const failed = phoneLine(call({ name: "Read", result: { preview: "x", is_error: true, raw: "" } }));
    expect(failed.querySelector(".kb-cvtool__dot")?.getAttribute("aria-label")).toBe("failed");
    expect(failed.querySelector('[data-testid="convview-toolline"]')?.className).toContain("kb-cvtool--err");
  });

  it("any other tool keeps the dot, and the desktop line never gets an icon", () => {
    const other = phoneLine(call({ name: "TodoWrite" }));
    expect(other.querySelector(".kb-cvtool__dot")?.classList.contains("kb-cvtool__dot--icon")).toBe(false);
    expect(other.querySelector(".kb-cvtool__dot svg")).toBeNull();
    cleanup();
    const desktop = line(call({ name: "Read" }));
    expect(desktop.querySelector(".kb-cvtool__dot--icon")).toBeNull();
    expect(desktop.querySelector(".kb-cvtool__dot svg")).toBeNull();
  });

  it("the disclosure says Output with a size badge, rotates a Chevron and keeps its own state", () => {
    const c = phoneLine(call({ result: { preview: "p", is_error: false, raw: "x".repeat(2500) } }));
    const btn = c.querySelector<HTMLElement>('[data-testid="convview-show-full"]')!;
    expect(btn.querySelector(".kb-convview__disc-label")?.textContent).toBe("Output");
    expect(btn.querySelector(".kb-convview__disc-badge")?.textContent).toBe("2.5k chars");
    expect(btn.querySelector("svg.kb-convview__disc-chev")).not.toBeNull();
    expect(btn.getAttribute("aria-label")).toBe("Show full result, 2.5k chars");
    expect(btn.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(btn);
    expect(btn.getAttribute("aria-expanded")).toBe("true");
    expect(btn.getAttribute("aria-label")).toBe("Hide full result, 2.5k chars");
    expect(c.querySelector('[data-testid="convview-raw"]')).not.toBeNull();
  });

  it("the desktop disclosure keeps its words and its private chevron", () => {
    const c = line(call());
    const btn = c.querySelector<HTMLElement>('[data-testid="convview-show-full"]')!;
    expect(btn.textContent).toBe("Show full result");
    expect(btn.hasAttribute("aria-label")).toBe(false);
    expect(btn.querySelector("svg.kb-convview__disc-chev path")?.getAttribute("d")).toBe("M6 3.5L10.5 8 6 12.5");
  });
});

describe("sizeBadge", () => {
  it("is plain under a thousand and scales above", () => {
    expect(sizeBadge(12)).toBe("12 chars");
    expect(sizeBadge(1200)).toBe("1.2k chars");
    expect(sizeBadge(25_000)).toBe("25k chars");
    expect(sizeBadge(2_500_000)).toBe("2.5M chars");
  });
});

describe("a truncated result (TURNSLIM)", () => {
  const stub = (): ToolItem =>
    call({
      result: { preview: "big", is_error: false, raw: "", raw_truncated: true, raw_bytes: 52_000 } as never,
    });

  it("shows its real size and a show-full button, and reads the turn once on open", async () => {
    const loadFull = vi.fn(async (_ordinal: number) => undefined);
    const { container, rerender } = render(
      <ConvFullContext.Provider value={loadFull}>
        <ConvToolLine item={stub()} ctx={EMPTY_CTX} hitKey="t-1:0" ordinal={7} />
      </ConvFullContext.Provider>,
    );
    const btn = container.querySelector<HTMLElement>('[data-testid="convview-show-full"]')!;
    expect(btn).not.toBeNull();
    expect(loadFull).not.toHaveBeenCalled();
    await act(async () => {
      fireEvent.click(btn);
    });
    expect(loadFull).toHaveBeenCalledTimes(1);
    expect(loadFull).toHaveBeenCalledWith(7);
    // The held turn is replaced by the full one: the body shows, the stub note is gone.
    const full = call({ result: { preview: "big", is_error: false, raw: "the full body" } });
    rerender(
      <ConvFullContext.Provider value={loadFull}>
        <ConvToolLine item={full} ctx={EMPTY_CTX} hitKey="t-1:0" ordinal={7} />
      </ConvFullContext.Provider>,
    );
    expect(container.querySelector('[data-testid="convview-raw"]')?.textContent).toBe("the full body");
    expect(container.querySelector('[data-testid="convview-raw-loading"]')).toBeNull();
    expect(loadFull).toHaveBeenCalledTimes(1);
  });

  it("without a loader or when the read finds nothing it says so instead of showing an empty body", async () => {
    const { container } = render(<ConvToolLine item={stub()} ctx={EMPTY_CTX} hitKey="t-1:0" ordinal={7} />);
    const btn = container.querySelector<HTMLElement>('[data-testid="convview-show-full"]')!;
    await act(async () => {
      fireEvent.click(btn);
    });
    expect(container.querySelector('[data-testid="convview-raw"]')).toBeNull();
    expect(container.querySelector('[data-testid="convview-raw-loading"]')).not.toBeNull();
  });
});

// TOOLVIEW - the typed view: a badge on the line, a body above the result disclosure.
type ViewOf<K extends string> = Extract<NonNullable<ToolItem["view"]>, { view: K }>;

const diffView = (over: Partial<ViewOf<"diff">> = {}): ViewOf<"diff"> => ({
  view: "diff",
  path: "f.ts",
  hunks: [{ old_start: 1, new_start: 1, lines: ["-old line", "+new line", " kept"] }],
  added: 1,
  removed: 1,
  synthesized: false,
  truncated: false,
  ...over,
});

const shellView = (over: Partial<ViewOf<"shell">> = {}): ViewOf<"shell"> => ({
  view: "shell",
  command: "ls -la",
  exit: 0,
  interrupted: false,
  background: false,
  ...over,
});

const todoView = (): ViewOf<"todo"> => ({
  view: "todo",
  items: [
    { text: "Write the parser", state: "done", group: null },
    { text: "Wire the route", state: "active", group: null },
    { text: "Document it", state: "pending", group: null },
  ],
  truncated: false,
});

const delegateView = (over: Partial<ViewOf<"delegate">> = {}): ViewOf<"delegate"> => ({
  view: "delegate",
  agent_id: "a-1",
  agent_type: "explorer",
  status: "completed",
  tool_calls: 4,
  tokens: 900,
  duration_ms: 42_000,
  background: false,
  ...over,
});

const RAW_DIFF = "--- a/f.ts\n+++ b/f.ts\n@@ -1 +1 @@\n-old line\n+new line\n kept";
const badge = (c: Element): Element | null => c.querySelector('[data-testid="convview-toolline"] [data-testid="convtool-badge"]');

describe("the typed view badge (TOOLVIEW)", () => {
  it("a call without a view has no badge and no typed body", () => {
    const c = line(call());
    expect(c.querySelector('[data-testid="convtool-badge"]')).toBeNull();
    expect(c.querySelector(".kb-cvtv-wrap")).toBeNull();
    expect(c.querySelector('[data-testid="convtool-view"]')).toBeNull();
    expect(c.querySelector('[data-testid="convview-toolline"]')?.textContent).toBe("Bashls -la");
  });

  it("diff: +N and -M in the add and delete tones, a zero side left out", () => {
    const both = badge(line(call({ view: diffView({ added: 3, removed: 1 }) })))!;
    expect(both.textContent).toBe("+3 -1");
    expect(both.querySelector(".kb-cvtv__b--add")?.textContent).toBe("+3");
    expect(both.querySelector(".kb-cvtv__b--del")?.textContent).toBe("-1");
    cleanup();
    const added = badge(line(call({ view: diffView({ added: 2, removed: 0 }) })))!;
    expect(added.textContent).toBe("+2");
    expect(added.querySelector(".kb-cvtv__b--del")).toBeNull();
    cleanup();
    const removed = badge(line(call({ view: diffView({ added: 0, removed: 5 }) })))!;
    expect(removed.textContent).toBe("-5");
    expect(removed.querySelector(".kb-cvtv__b--add")).toBeNull();
    cleanup();
    expect(badge(line(call({ view: diffView({ added: 0, removed: 0 }) })))).toBeNull();
  });

  it("shell: a non-zero exit in the error tone, interrupted, background; nothing for a clean run", () => {
    const failed = badge(line(call({ view: shellView({ exit: 2 }) })))!;
    expect(failed.textContent).toBe("exit 2");
    expect(failed.querySelector(".kb-cvtv__b--err")?.textContent).toBe("exit 2");
    cleanup();
    expect(badge(line(call({ view: shellView({ exit: 130, interrupted: true }) })))?.textContent).toBe("exit 130 \u00b7 interrupted");
    cleanup();
    expect(badge(line(call({ view: shellView({ exit: null, background: true }) })))?.textContent).toBe("background");
    cleanup();
    expect(badge(line(call({ view: shellView() })))).toBeNull();
    cleanup();
    const quiet = line(call({ view: shellView({ exit: null }) }));
    expect(badge(quiet)).toBeNull();
    // A shell view adds nothing under the line.
    expect(quiet.querySelector(".kb-cvtv-wrap")).toBeNull();
  });

  it("todo: done over total, and the list shows under the summary", () => {
    const c = line(call({ name: "TodoWrite", kind: "plan", headline: "3 items", view: todoView() }));
    expect(badge(c)?.textContent).toBe("1/3 done");
    expect(c.querySelectorAll('[data-testid="convtool-todo"]')).toHaveLength(3);
    expect(c.querySelector('[data-testid="convtool-diff-toggle"]')).toBeNull();
  });

  it("delegate: the status, then the tool calls; each only when known", () => {
    const c = line(call({ name: "Task", kind: "delegate", headline: "explore", view: delegateView() }));
    expect(badge(c)?.textContent).toBe("completed \u00b7 4 tool calls");
    expect(c.querySelector('[data-testid="convtool-delegate"]')?.textContent).toBe(
      "explorer \u00b7 completed \u00b7 4 tool calls \u00b7 900 tokens \u00b7 42 s",
    );
    cleanup();
    expect(badge(line(call({ view: delegateView({ status: null, tool_calls: 1 }) })))?.textContent).toBe("1 tool call");
    cleanup();
    expect(badge(line(call({ view: delegateView({ status: "running", tool_calls: null }) })))?.textContent).toBe("running");
    cleanup();
    expect(badge(line(call({ view: delegateView({ status: null, tool_calls: null }) })))).toBeNull();
  });
});

describe("a typed diff under the tool line (TOOLVIEW)", () => {
  const edit = (over: Partial<ToolItem> = {}): ToolItem =>
    call({ name: "Edit", kind: "file", headline: "f.ts", result: { preview: "edited", is_error: false, raw: RAW_DIFF }, view: diffView(), ...over });

  it("opens by itself, coloured, between the summary and the result disclosure", () => {
    const c = line(edit());
    const toggle = c.querySelector<HTMLElement>('[data-testid="convtool-diff-toggle"]')!;
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(toggle.textContent).toBe("Hide diff");
    const typed = c.querySelector('[data-testid="convtool-diff"]')!;
    expect(typed.textContent).toBe("@@ -1 +1 @@\n-old line\n+new line\n kept");
    expect(typed.querySelector(".kb-cvdiff__l--add")?.textContent).toBe("+new line");
    expect(typed.querySelector(".kb-cvdiff__l--del")?.textContent).toBe("-old line");
    const wrap = c.querySelector(".kb-cvtv-wrap")!;
    const summary = c.querySelector(".kb-cvtool__result")!;
    const rawwrap = c.querySelector(".kb-convview__rawwrap")!;
    expect(summary.compareDocumentPosition(wrap) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(wrap.compareDocumentPosition(rawwrap) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("the raw result is not opened or coloured as a diff: it stays behind Show full result", () => {
    const c = line(edit());
    expect(c.querySelector('[data-testid="convview-raw"]')).toBeNull();
    const btn = c.querySelector<HTMLElement>('[data-testid="convview-show-full"]')!;
    expect(btn.getAttribute("aria-expanded")).toBe("false");
    expect(btn.textContent).toBe("Show full result");
    fireEvent.click(btn);
    const pre = c.querySelector('[data-testid="convview-raw"]')!;
    expect(pre.textContent).toBe(RAW_DIFF);
    expect(pre.querySelector(".kb-cvdiff__l")).toBeNull();
  });

  it("its disclosure folds and reopens it", () => {
    const c = line(edit());
    const toggle = c.querySelector<HTMLElement>('[data-testid="convtool-diff-toggle"]')!;
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.textContent).toBe("Show diff");
    expect(c.querySelector('[data-testid="convtool-diff"]')).toBeNull();
    fireEvent.click(toggle);
    expect(c.querySelector('[data-testid="convtool-diff"]')).not.toBeNull();
  });

  it("a diff over the auto-open size stays closed until asked for", () => {
    const big = diffView({ hunks: [{ old_start: 1, new_start: 1, lines: [`+${"x".repeat(20_001)}`] }], removed: 0 });
    const c = line(edit({ view: big }));
    const toggle = c.querySelector<HTMLElement>('[data-testid="convtool-diff-toggle"]')!;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(c.querySelector('[data-testid="convtool-diff"]')).toBeNull();
    // Still a typed diff: the raw result does not open in its place.
    expect(c.querySelector('[data-testid="convview-raw"]')).toBeNull();
    fireEvent.click(toggle);
    expect(c.querySelector('[data-testid="convtool-diff"] .kb-cvdiff__l--add')).not.toBeNull();
  });

  it("shows for a call that has no result yet (a diff built from the arguments)", () => {
    const c = line(edit({ result: null, unpaired: true, view: diffView({ synthesized: true, hunks: [{ old_start: null, new_start: null, lines: ["-a", "+b"] }] }) }));
    expect(c.querySelector(".kb-cvtool__result")).toBeNull();
    expect(c.querySelector('[data-testid="convtool-diff"]')?.textContent).toBe("-a\n+b");
    expect(c.querySelector('[data-testid="convtool-note"]')?.textContent).toBe("From the call's arguments");
  });

  it("a view with no hunks leaves the raw diff as it is today", () => {
    const c = line(edit({ view: diffView({ hunks: [], added: 0, removed: 0 }) }));
    expect(c.querySelector(".kb-cvtv-wrap")).toBeNull();
    expect(c.querySelector('[data-testid="convview-raw"] .kb-cvdiff__l--add')?.textContent).toBe("+new line");
  });

  it("a view that arrives on a refetch takes over from the raw diff that had opened by itself", () => {
    const { container, rerender } = render(<ConvToolLine item={edit({ view: undefined })} ctx={EMPTY_CTX} hitKey="t-1:0" />);
    expect(container.querySelector('[data-testid="convview-raw"] .kb-cvdiff__l--add')).not.toBeNull();
    rerender(<ConvToolLine item={edit()} ctx={EMPTY_CTX} hitKey="t-1:0" />);
    expect(container.querySelector('[data-testid="convview-raw"]')).toBeNull();
    expect(container.querySelector('[data-testid="convtool-diff"] .kb-cvdiff__l--add')?.textContent).toBe("+new line");
  });

  it("on the phone the disclosure is labelled Diff and says what it does", () => {
    const c = phoneLine(edit());
    const toggle = c.querySelector<HTMLElement>('[data-testid="convtool-diff-toggle"]')!;
    expect(toggle.querySelector(".kb-convview__disc-label")?.textContent).toBe("Diff");
    expect(toggle.getAttribute("aria-label")).toBe("Hide diff");
    expect(toggle.querySelector("svg.kb-convview__disc-chev")).not.toBeNull();
  });
});
