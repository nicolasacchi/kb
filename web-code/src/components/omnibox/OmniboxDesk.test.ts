import { readFileSync } from "node:fs";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { GdCoachMark } from "../../commands/learn";
import { OmniboxHeadLead, OmniboxKeys, OmniboxLegend } from "./OmniboxDesk";

// DK-CODE-B - the desktop-only Omnibox parts.
describe("OmniboxHeadLead", () => {
  it("renders a Search svg icon, and a repo chip only when scoped", () => {
    const scoped = renderToStaticMarkup(createElement(OmniboxHeadLead, { repo: "kb", commandMode: false }));
    expect(scoped).toContain("<svg");
    expect(scoped).toContain('class="kbc-omnibox__repo"');
    expect(scoped).toContain('title="Searching in kb"');
    expect(scoped).toContain(">kb</span>");
    const unscoped = renderToStaticMarkup(createElement(OmniboxHeadLead, { commandMode: false }));
    expect(unscoped).toContain("<svg");
    expect(unscoped).not.toContain("kbc-omnibox__repo");
  });

  it("drops the chip in command mode but keeps the icon", () => {
    const out = renderToStaticMarkup(createElement(OmniboxHeadLead, { repo: "kb", commandMode: true }));
    expect(out).toContain("<svg");
    expect(out).not.toContain("kbc-omnibox__repo");
  });
});

describe("OmniboxKeys / OmniboxLegend", () => {
  it("search legend: Tab and Esc are keycaps, arrow and enter are icons, the words stay", () => {
    const out = renderToStaticMarkup(createElement(OmniboxKeys, { commandMode: false }));
    expect(out).toContain('<kbd class="kb-keycap">Tab</kbd>');
    expect(out).toContain('<kbd class="kb-keycap">Esc</kbd>');
    expect((out.match(/<svg/g) ?? []).length).toBe(3);
    for (const w of ["row", "section", "open", "close"]) expect(out).toContain(w);
  });

  it("command legend has run and no section", () => {
    const out = renderToStaticMarkup(createElement(OmniboxKeys, { commandMode: true }));
    expect(out).toContain("run");
    expect(out).not.toContain("section");
    expect(out).not.toContain(">Tab<");
  });

  it("the prefix legend renders every prefix as a keycap", () => {
    const out = renderToStaticMarkup(createElement(OmniboxLegend, { prefix: ">" }));
    expect((out.match(/class="kb-keycap"/g) ?? []).length).toBe(5);
  });
});

describe("GdCoachMark close", () => {
  it("is an icon, not the literal cross, and keeps its hooks", () => {
    const out = renderToStaticMarkup(createElement(GdCoachMark, { onClose: () => undefined }));
    expect(out).not.toContain("✕");
    const btn = /<button\b[^>]*data-kbc-coachmark-close[^>]*>[\s\S]*?<\/button>/.exec(out)?.[0] ?? "";
    expect(btn).toContain("<svg");
    expect(btn).toContain('aria-label="dismiss"');
    expect(out).toContain("data-kbc-coachmark");
    expect(out).toContain('role="note"');
  });
});

describe("owned CSS regions carry no raw font sizes", () => {
  const read = (rel: string) => readFileSync(new URL(`../../styles/${rel}`, import.meta.url), "utf8");
  const raw = /font-size:\s*[\d.]+(px|rem|em)/;

  it("desk/find.css and commands.css have none", () => {
    expect(raw.test(read("desk/find.css"))).toBe(false);
    expect(raw.test(read("commands.css"))).toBe(false);
  });

  it("the .kbc-search-mini and .kbc-omnibox regions of search.css have none", () => {
    const css = read("search.css");
    const start = css.indexOf("/* --- top-bar / home search button");
    const end = css.indexOf("/* --- /search page");
    expect(start).toBeGreaterThan(-1);
    expect(end).toBeGreaterThan(start);
    expect(raw.test(css.slice(start, end))).toBe(false);
  });
});
