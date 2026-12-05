// CVVIEW - link segments and highlights render as plain React elements.

import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ConvHighlightContext, ConvText, LINK_TOOLTIP, safeHref } from "./ConvText";
import { EMPTY_CTX } from "./convLinks";

describe("safeHref", () => {
  it("allows http(s) and site-relative links only", () => {
    expect(safeHref("https://example.org/a")).toBe("https://example.org/a");
    expect(safeHref("/a/kb/doc.html")).toBe("/a/kb/doc.html");
    for (const bad of ["javascript:alert(1)", "data:text/html,x", "//evil.example", "", undefined]) expect(safeHref(bad)).toBeNull();
  });
});

describe("ConvText", () => {
  it("renders a url as a real anchor with rel and the link tooltip", () => {
    const html = renderToString(<ConvText text="see https://example.org/x now" ctx={EMPTY_CTX} />);
    expect(html).toContain('href="https://example.org/x"');
    expect(html).toContain('rel="noopener noreferrer"');
    expect(html).toContain(LINK_TOOLTIP);
  });

  it("escapes text: markup in a transcript is never HTML", () => {
    const html = renderToString(<ConvText text="<img src=x onerror=alert(1)>" ctx={EMPTY_CTX} />);
    expect(html).not.toContain("<img");
    expect(html).toContain("&lt;img");
  });

  it("marks the query from the highlight context", () => {
    const html = renderToString(
      <ConvHighlightContext.Provider value={{ query: "pars", activeKey: "k" }}>
        <ConvText text="the Parser parses" ctx={EMPTY_CTX} hitKey="k" />
      </ConvHighlightContext.Provider>,
    );
    expect(html.match(/<mark/g)?.length).toBe(2);
    expect(html).toContain('data-active="true"');
  });

  it("highlights nothing for a one-character query", () => {
    const html = renderToString(
      <ConvHighlightContext.Provider value={{ query: "p", activeKey: null }}>
        <ConvText text="parser" ctx={EMPTY_CTX} />
      </ConvHighlightContext.Provider>,
    );
    expect(html).not.toContain("<mark");
  });
});
