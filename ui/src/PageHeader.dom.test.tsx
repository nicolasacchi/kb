// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { PageHeader } from "./PageHeader";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
});
function mount(node: ReactElement) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(node));
  return host;
}
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const cssPath = (rel: string): string => decodeURIComponent(import.meta.url.replace(/^file:\/\//, "").replace(/[^/]*$/, "")) + rel.slice(2);

describe("PageHeader (ui)", () => {
  it("is a div (never a header) with the title in an h1", () => {
    const el = mount(<PageHeader title="Library" />);
    expect(el.firstElementChild!.tagName).toBe("DIV");
    expect(el.querySelector("header")).toBeNull();
    expect(el.querySelector("h1")!.textContent).toBe("Library");
  });

  it("renders kicker, meta, actions and lede only when given", () => {
    const bare = mount(<PageHeader title="T" />);
    for (const c of ["kicker", "meta", "actions", "lede"]) expect(bare.querySelector(`.kb-pagehead__${c}`)).toBeNull();
    act(() => root!.unmount());
    bare.remove();
    const el = mount(<PageHeader title="T" kicker="K" meta="M" actions={<button>Go</button>} lede="L" />);
    expect(el.querySelector(".kb-pagehead__kicker")!.textContent).toBe("K");
    expect(el.querySelector(".kb-pagehead__meta")!.textContent).toBe("M");
    expect(el.querySelector(".kb-pagehead__actions button")!.textContent).toBe("Go");
    expect(el.querySelector("p.kb-pagehead__lede")!.textContent).toBe("L");
  });

  it("titleClassName rides the h1 and className the outer div", () => {
    const el = mount(<PageHeader title="T" titleClassName="mine" className="outer" />);
    expect(el.querySelector("h1")!.className).toBe("kb-pagehead__title mine");
    expect(el.firstElementChild!.className).toBe("kb-pagehead outer");
  });

  it("no size is exactly size=hero, and title is the only different one", () => {
    const none = renderToString(<PageHeader title="T" lede="L" />);
    expect(none).toBe(renderToString(<PageHeader title="T" lede="L" size="hero" />));
    expect(none).toContain('data-size="hero"');
    expect(renderToString(<PageHeader title="T" lede="L" size="title" />)).toContain('data-size="title"');
  });

  it("css: hero is the base title size, title overrides it, tokens only", () => {
    const css = fs.readFileSync(cssPath("./pageheader.css"), "utf8");
    expect(css).toMatch(/\.kb-pagehead__title\s*\{[^}]*font-size:\s*var\(--fs-hero\)/);
    expect(css).toMatch(/\[data-size="title"\][^{]*\{[^}]*font-size:\s*var\(--fs-title\)/);
    expect(css).not.toMatch(/font-size:\s*[0-9]/);
  });
});
