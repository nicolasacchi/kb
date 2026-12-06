// @vitest-environment jsdom
// CVLOOK - the one-line tool call: outcome dot, name, headline, expandable result, diff colouring.

import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { ConvToolLine, toolStatus, type ToolItem } from "./ConvToolLine";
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
