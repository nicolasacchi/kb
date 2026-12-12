import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { StaticRouter } from "react-router";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import type { ReviewDetailPr, ReviewFinding, ReviewReport } from "../../api/types";
import { Icon } from "../iconSet";
import ReportHero from "./ReportHero";

// POLISH-CODE - the Room hero's two small contracts the reviews of the desktop Room asked to see pinned:
// the "authored by you" chip draws the Pen icon (zero included), and the hero title is a real heading that
// is only clipped, never removed, so it stays in the accessibility tree.

function render(findings: ReviewFinding[]): string {
  const review = {
    id: 7,
    title: "A review title",
    head_ref: "feature",
    base_ref: "main",
    state: "open",
    patchsets: [],
  } as unknown as ReviewDetailPr;
  const html = renderToStaticMarkup(
    h(
      StaticRouter,
      { location: "/" },
      h(ReportHero, {
        repo: "r",
        review,
        report: {} as unknown as ReviewReport,
        findings,
        files: [],
        onFilterFindings: () => {},
      }),
    ),
  );
  return html.replace(/<!-- -->/g, "");
}

const manual = (over: Partial<ReviewFinding> = {}) =>
  ({ origin: "manual", superseded: false, severity: "concern", ...over }) as unknown as ReviewFinding;

function chip(html: string): string {
  const at = html.indexOf("data-kbc-room-hero-manual=");
  expect(at, "manual chip is rendered").toBeGreaterThan(-1);
  const end = html.indexOf("</span>", at);
  return html.slice(at, end);
}

describe("ReportHero (POLISH-CODE)", () => {
  const pen = renderToStaticMarkup(h(Icon.Pen));

  it("draws the Pen icon inside the `authored by you` chip, with the live manual count", () => {
    const body = chip(render([manual(), manual(), manual({ superseded: true })]));
    expect(body).toContain('data-kbc-room-hero-manual="2"');
    expect(body).toContain(pen);
    expect(body).toContain("authored by you: 2");
  });

  it("keeps the chip (and its Pen) at zero: the room never hides an absence", () => {
    const body = chip(render([]));
    expect(body).toContain('data-kbc-room-hero-manual="0"');
    expect(body).toContain(pen);
    expect(body).toContain("authored by you: 0");
  });

  it("renders the hero title as a heading that stays in the tree", () => {
    const html = render([]);
    expect(html).toMatch(/<h2 class="kbc-room-hero__title" data-kbc-room-hero-title="true">A review title<\/h2>/);
  });

  it("hides that heading by clipping it, never with display:none or visibility:hidden", () => {
    const css = readFileSync(fileURLToPath(new URL("../../styles/desk/review-room.css", import.meta.url)), "utf8");
    const rule = /\.kbc-room-hero__title\s*\{([^}]*)\}/.exec(css);
    expect(rule, "the desk rule exists").not.toBeNull();
    const decls = rule![1];
    expect(decls).toMatch(/clip:\s*rect\(0 0 0 0\)/);
    expect(decls).toMatch(/width:\s*1px/);
    expect(decls).toMatch(/height:\s*1px/);
    expect(decls).not.toMatch(/display:\s*none/);
    expect(decls).not.toMatch(/visibility:\s*hidden/);
  });
});
