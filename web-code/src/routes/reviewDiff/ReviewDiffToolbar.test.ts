import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { StaticRouter } from "react-router";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import ReviewDiffToolbar, { type ReviewDiffToolbarProps } from "./ReviewDiffToolbar";
import { EMPTY_DRAFTS } from "../../lib/reviewDrafts";
import { Icon } from "../../components/iconSet";

// OL C5 — the review-diff toolbar is one ViewBar of labelled clusters. The
// More menu is closed in a static render, so everything marked up here is a
// control that is VISIBLE in the bar; the budget is nine.
const noop = () => {};
function props(over: Partial<ReviewDiffToolbarProps> = {}): ReviewDiffToolbarProps {
  return {
    repo: "r",
    id: 1,
    title: "T",
    patchsets: [],
    psSel: null,
    psRange: null,
    authorOnly: false,
    onSetAuthorOnly: noop,
    psQuery: "1",
    activePsNum: 1,
    onSetPs: noop,
    viewedCount: 0,
    filesCount: 3,
    pct: 0,
    mode: "unified",
    onSetView: noop,
    overlay: "all",
    onSetOverlay: noop,
    ctxDial: 3,
    onSetCtx: noop,
    noiseMode: "shown",
    onSetNoiseMode: noop,
    noiseStats: { total: 0, labelled: 0, byClass: new Map() },
    isMobile: false,
    mapOpen: false,
    mapParamOpen: false,
    onSetMapOpen: noop,
    draftsOpen: false,
    onSetDraftsOpen: noop,
    drafts: EMPTY_DRAFTS,
    tourOn: false,
    tourStops: [],
    tourStepIdx: 0,
    onStartTour: noop,
    onExitTour: noop,
    hasPrev: false,
    hasNext: true,
    cursorIdx: 0,
    onGoFile: noop,
    filesOpen: false,
    onSetFilesOpen: noop,
    jump: "",
    onSetJump: noop,
    jumpHits: [],
    paths: [],
    onSetHelpOpen: noop,
    onPickFile: noop,
    filesMode: "changed",
    onSetFilesMode: noop,
    ...over,
  } as ReviewDiffToolbarProps;
}
const render = (over?: Partial<ReviewDiffToolbarProps>) =>
  renderToStaticMarkup(h(StaticRouter, { location: "/" }, h(ReviewDiffToolbar, props(over))));
const count = (html: string, needle: string) => html.split(needle).length - 1;
/// The text a reader of the DOM gets from an element's markup: tags and React's
/// text-node separators stripped.
const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, "");
/// The opening tag (and everything up to its closing `>`) that carries a hook.
const tagWith = (html: string, hook: string) => {
  const at = html.indexOf(hook);
  if (at < 0) return "";
  return html.slice(html.lastIndexOf("<", at), html.indexOf("</button>", at) + "</button>".length);
};

describe("ReviewDiffToolbar (OL C5)", () => {
  it("draws four labelled clusters in reading order and keeps the shell hooks", () => {
    const html = render();
    // DK-CODEREV-B: the four legend words stay in the DOM (assistive tech) but
    // are visually hidden (`hideLegends`), so the row paints no cluster captions.
    const legends = [...html.matchAll(/kb-viewbar__legend kb-viewbar__sr">([^<]+)</g)].map((m) => m[1]);
    expect(legends).toEqual(["Patchset", "Navigate", "View", "Unsent"]);
    expect(html).not.toContain('kb-viewbar__legend">');
    expect(html).toContain("data-kbc-rdiff-toolbar");
    for (const hook of ["back", "title", "help", "files-toggle"]) {
      expect(html).toContain(`data-kbc-rdiff-${hook}`);
    }
  });

  it("shows exactly nine controls on desktop; Lanes and Show map wait in More", () => {
    const html = render();
    const visible = [
      "data-kbc-rdiff-ps=", // patchset chip
      "data-kbc-review-progress=",
      "data-kbc-rdiff-jump=",
      "data-kbc-rdiff-tour-start",
      'data-kbc-diff-mode-toggle="unified"',
      "data-kbc-rdiff-files-mode=\"changed\"",
      "data-kbc-rdiff-ctx=",
      "data-kbc-rdiff-noise=",
      "data-kbc-rdiff-drafts-toggle=",
    ];
    for (const v of visible) expect(html, v).toContain(v);
    expect(count(html, "kb-viewbar__legend")).toBe(4);
    expect(html).toContain("data-kb-viewbar-more");
    expect(html).not.toContain("data-kbc-rdiff-overlay-select");
    expect(html).not.toContain("data-kbc-rdiff-map-toggle");
  });

  it("drops the overlay counts and renders the noise census as the Hide noise caption", () => {
    const html = render();
    expect(html).not.toContain("overlay-counts");
    expect(html).toContain("Hide noise");
    expect(html).toContain("data-kbc-rdiff-noise-census");
  });

  it("keeps Drafts visible with its count label, contiguous as `Drafts 0`", () => {
    const html = render();
    expect(html).toMatch(/data-kbc-rdiff-drafts-toggle="0"[^>]*>.*Drafts/s);
    expect(text(tagWith(html, 'data-kbc-rdiff-drafts-toggle="0"'))).toMatch(/Drafts 0/);
    // The count is a badge the accessible name does not read.
    expect(html).toMatch(/kb-viewbar__badge" aria-hidden="true">0</);
    const withThree = render({
      drafts: { ...EMPTY_DRAFTS, drafts: [{}, {}, {}] as unknown as typeof EMPTY_DRAFTS.drafts },
    });
    expect(text(tagWith(withThree, 'data-kbc-rdiff-drafts-toggle="3"'))).toMatch(/Drafts 3/);
  });

  it("draws Tour, Hide noise, Drafts and the help key icon-only with their words kept hidden (DK-CODEREV-B)", () => {
    const html = render({ tourStops: [{} as never] });
    for (const hook of [
      "data-kbc-rdiff-tour-start",
      "data-kbc-rdiff-noise=",
      "data-kbc-rdiff-drafts-toggle=",
      "data-kbc-rdiff-help",
    ]) {
      const tag = tagWith(html, hook);
      expect(tag, hook).toContain("<svg");
      // The word is in the DOM (sr-only span or aria-label), never painted as text.
      expect(tag, hook).toMatch(/kb-viewbar__sr|aria-label=/);
    }
    expect(text(tagWith(html, "data-kbc-rdiff-tour-start"))).toBe("Tour");
    expect(text(tagWith(html, "data-kbc-rdiff-noise="))).toBe("Hide noise");
    // Text stays on the segments and the Context select.
    expect(html).toContain(">Changed<");
    expect(html).toContain(">All<");
    expect(html).toContain("data-kbc-rdiff-ctx");
    // The `?` glyph button is the Keyboard icon now.
    expect(tagWith(html, "data-kbc-rdiff-help")).not.toContain(">?<");
  });

  it("shows the interdiff sentence as an Info icon with the sentence as its name and hidden text", () => {
    const html = render({
      psRange: { from: 1, to: 2 },
      psSel: { from: 1, to: 2 },
    });
    const at = html.indexOf("data-kbc-rdiff-ps-note");
    expect(at).toBeGreaterThan(0);
    const span = html.slice(html.lastIndexOf("<span", at), html.indexOf("</span></span>", at));
    expect(span).toContain("<svg");
    expect(span).toMatch(/aria-label="interdiff/);
    expect(span).toMatch(/title="interdiff/);
    expect(text(span)).toContain("interdiff");
  });

  it("draws the back link as an arrow with its word kept hidden (DK-CODEREV-B)", () => {
    const html = render();
    const tag = html.slice(html.indexOf("<a "), html.indexOf("</a>") + 4);
    expect(tag).toContain("data-kbc-rdiff-back");
    expect(tag).toContain("<svg");
    expect(text(tag)).toBe("Review");
    expect(tag).toContain("kb-viewbar__sr");
  });

  it("puts the title and the bar on one flex row at desktop widths (source pin)", () => {
    const css = readFileSync(fileURLToPath(new URL("../../styles/desk/review-diff.css", import.meta.url)), "utf8");
    expect(css).toMatch(/--rdiff-toolbar-h:\s*var\(--rdiff-stick-top/);
    // POLISH-CODE: the bar is content-sized and the title takes the slack (it is not clamped at 12ch at every
    // width); the row is one line, so the title shrinks before the clusters wrap.
    expect(css).toMatch(/\.kb-viewbar\s*\{[^}]*order:\s*0;[^}]*flex:\s*0 1 auto/);
    const rule = /\.kbc-rdiff__toolbar \.kbc-rdiff__title\s*\{([^}]*)\}/.exec(css);
    expect(rule, "the desk title rule exists").not.toBeNull();
    expect(rule![1]).toMatch(/flex:\s*1 \d+ 12ch/);
    expect(rule![1]).toMatch(/min-width:\s*8ch/);
    expect(rule![1]).not.toMatch(/max-width:\s*12ch/);
    expect(rule![1]).toMatch(/max-width:\s*\d+ch/);
    expect(/\.kbc-rdiff__toolbar\s*\{([^}]*)\}/.exec(css)![1]).toMatch(/flex-wrap:\s*nowrap/);
  });

  it("draws the Drafts toggle with the Pen note icon (POLISH-CODE)", () => {
    const tag = tagWith(render(), 'data-kbc-rdiff-drafts-toggle="0"');
    expect(tag).toContain(renderToStaticMarkup(h(Icon.Pen)));
  });

  it("puts the census on the Hide noise button as its title and description (POLISH-CODE)", () => {
    const html = render({
      noiseStats: { total: 4, labelled: 3, byClass: new Map() },
    });
    const tag = html.slice(html.lastIndexOf("<button", html.indexOf("data-kbc-rdiff-noise=")), html.indexOf("data-kbc-rdiff-noise=") + 400);
    const open = tag.slice(0, tag.indexOf(">") + 1);
    expect(open).toContain('title="Hide noise: 3/4 hunks labelled');
    const described = /aria-describedby="([^"]+)"/.exec(open);
    expect(described, "the button is described by the census").not.toBeNull();
    const span = html.slice(html.indexOf(`id="${described![1]}"`));
    expect(span).toContain("data-kbc-rdiff-noise-census");
    expect(text(span.slice(0, span.indexOf("</span>")))).toContain("3/4 hunks labelled");
    // The name and the hook are unchanged.
    expect(open).toContain('aria-label="Hide noise"');
  });

  it("draws ONE phone row: back, title, files toggle, prev/next and More (PH2-CREV-DIFF)", () => {
    const html = render({ isMobile: true });
    for (const hook of [
      "back",
      "title",
      "files-toggle",
      "prev-file",
      "next-file",
      "more",
    ]) {
      expect(html, hook).toContain(`data-kbc-rdiff-${hook}`);
    }
    expect(html).toContain("kbc-rdiff__toolbar--phone");
    // The files toggle keeps its accessible name and carries the n/m badge.
    expect(html).toMatch(/aria-label="jump to file"[^>]*>.*0\/3/s);
    // No ViewBar strip on the phone: it was the horizontally scrolling row.
    expect(html).not.toContain("kb-viewbar");
  });

  it("does not render the Layout segment or the jump input on a phone", () => {
    const html = render({ isMobile: true });
    expect(html).not.toContain("data-kbc-rdiff-jump");
    expect(html).not.toContain("data-kbc-diff-mode-toggle");
    expect(html).not.toContain("kbc-rdiff__jump");
    // The standalone `?` is a sheet row now, and the sheet is closed here.
    expect(html).not.toContain("kbc-rdiff__help");
  });

  it("keeps the desktop toolbar byte-for-byte on a fine pointer", () => {
    const html = render({ isMobile: false });
    expect(html).toContain("data-kbc-rdiff-jump");
    expect(html).toContain("kbc-rdiff__help");
    expect(html).not.toContain("kbc-rdiff__toolbar--phone");
    expect(html).not.toContain("data-kbc-rdiff-more");
  });
});
