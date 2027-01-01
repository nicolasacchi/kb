// @vitest-environment jsdom
// FILEVIEW - a page from a folder can do nothing. What a browser makes of it is in tests/e2e/spa-terminal-files-view.spec.ts.
import { describe, expect, it } from "vitest";
import { STILL_POLICY, stillPage } from "./stillPage";

const read = (html: string): Document => new DOMParser().parseFromString(stillPage(html), "text/html");

describe("stillPage", () => {
  it("the policy is the first thing in the document and lets nothing in from outside", () => {
    const doc = read("<!doctype html><html><head><title>T</title><style>p{color:red}</style></head><body><p>Hi</p></body></html>");
    expect(doc.head.firstElementChild?.getAttribute("http-equiv")).toBe("Content-Security-Policy");
    expect(doc.head.firstElementChild?.getAttribute("content")).toBe(STILL_POLICY);
    expect(STILL_POLICY).toMatch(/^default-src 'none';/);
    expect(STILL_POLICY).not.toMatch(/https?:|\*|'self'|script-src|connect-src|frame-src/);
    expect([doc.querySelector("p")?.textContent, doc.querySelector("style")?.textContent]).toEqual(["Hi", "p{color:red}"]);
    expect(doc.doctype).not.toBeNull();
  });

  it.each([
    ["a script", "<script>1</script>"],
    ["a page that moves by itself", '<meta http-equiv="refresh" content="0;url=https://a.example">'],
    ["a policy of its own", '<meta http-equiv="Content-Security-Policy" content="default-src *">'],
    ["a base address", '<base href="https://a.example/">'],
    ["a connection made early", '<link rel="preconnect" href="https://a.example">'],
    ["a frame", '<iframe srcdoc="<b>x</b>"></iframe>'],
    ["an object", '<object data="/x"></object><embed src="/x">'],
    ["a hidden tree, and an artifact's prompt", '<template shadowrootmode="open"><a href="/x">x</a></template><template id=kb-prompt>the prompt</template>'],
  ])("%s is gone", (_what, html) => {
    const out = stillPage(`<p>stays</p>${html}`);
    expect(out).toContain("<p>stays</p>");
    expect(out).not.toMatch(/a\.example|<script|<template|<iframe|<object|<embed|<base|<link|the prompt/);
    expect(read(html).querySelectorAll("meta[http-equiv]")).toHaveLength(1);
  });

  it("no link leads anywhere, in HTML, SVG or MathML, and no animation gives one back", () => {
    const doc = read(
      '<a href="https://a.example">1</a><a href="#there">2</a><map><area href="/x"></map>' +
        '<svg><a xlink:href="/x"><set attributeName="href" to="/x"/><animate attributeName="xlink:href" to="/x"/><text>3</text></a></svg>' +
        '<math href="/x"><mi href="/x">4</mi></math>',
    );
    expect(doc.body.textContent).toBe("1234");
    expect([...doc.querySelectorAll("*")].filter((e) => e.hasAttribute("href") || e.hasAttribute("xlink:href"))).toEqual([]);
    expect(doc.querySelector("set, animate")).toBeNull();
  });

  it("what is only words in the first reading is no link in the frame's", () => {
    // The second form goes away when the text is read again, and the style ends earlier then.
    const again = (inner: string): string => `<form><math><mtext></form><form><mglyph><style></math>${inner}`;
    for (const html of [again('<a href="https://a.example/">x</a>'), again(again('<a href="https://a.example/">x</a><iframe src="/x"></iframe>'))]) {
      expect(read(html).querySelectorAll("[href], iframe")).toHaveLength(0);
      expect(read(html).head.firstElementChild?.getAttribute("content")).toBe(STILL_POLICY);
    }
  });

  it("the parts of a drawing inside the file stay", () => {
    const doc = read('<svg><use href="#icon"/><image href="data:image/png;base64,AA"/><image href="https://a.example/x.png"/></svg>');
    expect([...doc.querySelectorAll("use, image")].map((e) => e.getAttribute("href"))).toEqual(["#icon", "data:image/png;base64,AA", null]);
  });

  it("a page without a doctype gets none", () => {
    expect(read("<p>old</p>").doctype).toBeNull();
  });
});
