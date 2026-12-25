import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { Symbol } from "../api/types";
import OutlineRail from "./OutlineRail";

function sym(ordinal: number, name: string, kind: string, from: number, to: number): Symbol {
  return {
    ordinal,
    name,
    kind,
    line_start: from,
    line_end: to,
    col_start: 0,
    col_end: 0,
    container: null,
    signature: null,
    doc: null,
  };
}

const SYMBOLS = [sym(0, "Store", "struct", 1, 5), sym(1, "open", "fn", 7, 20), sym(2, "close", "fn", 22, 30)];
const rows = (html: string) => html.match(/<button\b[^>]*>/g) ?? [];

describe("OutlineRail", () => {
  it("marks the symbol around the caret, and only that one", () => {
    const html = renderToStaticMarkup(h(OutlineRail, { symbols: SYMBOLS, currentLine: 9, onJump: () => {} }));
    const here = rows(html).filter((r) => r.includes('aria-current="location"'));
    expect(here).toHaveLength(1);
    expect(here[0]).toContain('title="open');
  });

  it("is one tab stop, on the current symbol, else on the first", () => {
    const stops = (line: number | null) =>
      rows(
        renderToStaticMarkup(h(OutlineRail, { symbols: SYMBOLS, currentLine: line, onJump: () => {} })),
      ).map((r) => r.includes('tabindex="0"'));
    expect(stops(25)).toEqual([false, false, true]);
    expect(stops(null)).toEqual([true, false, false]);
  });

  it("names the kinds only where they differ", () => {
    const heads = [sym(0, "Install", "heading", 1, 4), sym(1, "Use", "heading", 5, 9)];
    const mixed = renderToStaticMarkup(h(OutlineRail, { symbols: SYMBOLS, onJump: () => {} }));
    const same = renderToStaticMarkup(h(OutlineRail, { symbols: heads, onJump: () => {} }));
    expect(mixed).toContain("kbc-outline__kind");
    expect(same).not.toContain("kbc-outline__kind");
  });
});
