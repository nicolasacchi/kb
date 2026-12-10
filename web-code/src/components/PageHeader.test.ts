import { describe, expect, it } from "vitest";
import { createElement } from "react";
import { renderToString } from "react-dom/server";
import PageHeader from "./PageHeader";

// OL-P2 — a top-level <header> maps to the banner landmark and the Spine is
// already the page's one banner, so PageHeader must not emit one.
describe("PageHeader", () => {
  it("renders a div, never a header element", () => {
    const html = renderToString(
      createElement(PageHeader, { title: "Reviews", lede: "l", actions: "a", kicker: "k", className: "x" }),
    );
    expect(html).not.toContain("<header");
    expect(html).toContain('class="kbc-page-head x"');
    expect(html).toContain("<h1");
  });

  // PH2-CSHELL - the phone clamps the lede and sets the title step in CSS; both
  // hang off these class hooks and the title stays the page's one h1.
  it("keeps the title h1 and lede hooks the phone sheet styles, and no lede when none is given", () => {
    const withLede = renderToString(createElement(PageHeader, { title: "T", lede: "l" }));
    expect(withLede).toContain('class="kbc-page-head__title"');
    expect(withLede).toContain('class="kbc-page-head__lede"');
    const bare = renderToString(createElement(PageHeader, { title: "T" }));
    expect(bare).not.toContain("kbc-page-head__lede");
    expect(bare.match(/<h1\b/g)).toHaveLength(1);
  });

  // DK-CODE-A - `size="title"` is an opt-in modifier; the default markup is
  // exactly what it was, and the element stays a div with one h1.
  it("size=title adds only the modifier class; the default is byte-identical", () => {
    const base = renderToString(createElement(PageHeader, { title: "T", lede: "l", className: "x" }));
    const hero = renderToString(createElement(PageHeader, { title: "T", lede: "l", className: "x", size: "hero" }));
    expect(hero).toBe(base);
    const title = renderToString(createElement(PageHeader, { title: "T", lede: "l", className: "x", size: "title" }));
    expect(title).toContain('class="kbc-page-head kbc-page-head--title x"');
    expect(title.replace(" kbc-page-head--title", "")).toBe(base);
    expect(title).not.toContain("<header");
    expect(title.match(/<h1\b/g)).toHaveLength(1);
  });
});
