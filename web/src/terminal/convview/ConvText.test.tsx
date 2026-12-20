// CVVIEW - link segments and highlights render as plain React elements.

import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ConvHighlightContext, ConvText, hrefHost, LINK_TOOLTIP, linkHostSuffix, linkTitle, safeHref } from "./ConvText";
import { EMPTY_CTX } from "./convLinks";

describe("safeHref", () => {
  it("allows http(s) and site-relative links only", () => {
    expect(safeHref("https://example.org/a")).toBe("https://example.org/a");
    expect(safeHref("/a/kb/doc.html")).toBe("/a/kb/doc.html");
    for (const bad of ["javascript:alert(1)", "data:text/html,x", "//evil.example", "", undefined]) expect(safeHref(bad)).toBeNull();
  });
});

describe("ConvText", () => {
  it("renders a url as a real anchor with rel, and its title is the real href", () => {
    const html = renderToString(<ConvText text="see https://example.org/x now" ctx={EMPTY_CTX} />);
    expect(html).toContain('href="https://example.org/x"');
    expect(html).toContain('rel="noopener noreferrer"');
    expect(html).toContain('title="https://example.org/x"');
    // The label IS the url: nothing to disclose after it.
    expect(html).not.toContain("kb-convview__linkhost");
  });

  it("a session-file link keeps its hint and the tooltip sentence and adds the href", () => {
    expect(linkTitle("/a/kb/x.html", "Doc title")).toBe(`Doc title - ${LINK_TOOLTIP} (/a/kb/x.html)`);
    expect(linkTitle("https://example.org/p")).toBe("https://example.org/p");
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

describe("link destination", () => {
  it("names the host when the label does not", () => {
    expect(hrefHost("https://docs.example.org:8080/a?b#c")).toBe("docs.example.org:8080");
    expect(hrefHost("/site/relative")).toBeNull();
    expect(linkHostSuffix("https://example.org/path", "docs")).toBe("example.org");
    expect(linkHostSuffix("https://example.org/path", "Safe-looking bank.com")).toBe("example.org");
  });

  it("stays quiet when the label already is the url or its host, or the link has no host", () => {
    expect(linkHostSuffix("https://example.org/path", "https://example.org/path")).toBeNull();
    expect(linkHostSuffix("https://example.org/path", "example.org/path/")).toBeNull();
    expect(linkHostSuffix("https://example.org/path", "Example.org")).toBeNull();
    expect(linkHostSuffix("/a/kb/x.html", "x")).toBeNull();
  });
});

describe("ConvText reference kinds (static)", () => {
  it("renders the dispatch and session kinds as anchors carrying the in-app path, no target", () => {
    const ctx = { ...EMPTY_CTX, sid: "11111111-2222-3333-4444-555555555555", dispatch: { enabled: true } };
    const html = renderToString(<ConvText text="d-4 0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d" ctx={ctx} />);
    expect(html).toContain('href="/dispatch?session=11111111-2222-3333-4444-555555555555&amp;act=d-4"');
    expect(html).toContain('href="/sessions/0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d"');
    expect(html).not.toContain("target=");
  });
});
