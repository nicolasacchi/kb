import { test, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { SIZES, answer, attachAggregate, noHorizontalOverflow, probeSurface, sweepTargets, type Region } from "./fixtures/phone2-probe";

// PHUI2 unit 0b - Library probe (web): the gallery in grid, list, press and projects views. Answers Q3
// (do Index rows overlap at 390? VirtualList stride 32 against the painted row height). Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const COMMON: Record<string, Region> = {
  spine: { sel: ".kb-head" },
  "view bar": { sel: "[data-kb-viewbar]" },
  "view bar controls": { sel: "[data-kb-viewbar] button, [data-kb-viewbar] select", all: true },
  "gallery body": { sel: ".gallery" },
  "front page": { sel: '[data-testid="frontpage"]' },
  "first card": { sel: ".kb-card" },
  cards: { sel: ".kb-card", all: true },
  "tab bar": { sel: ".kb-tabbar" },
};

const open = (qs: string, ready: string) => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}/?kb=canon${qs}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};

for (const [name, qs, ready] of [
  ["library-grid", "", ".kb-card"],
  ["library-press", "&view=press", ".kb-head"],
  ["library-projects", "&view=projects", ".kb-head"],
] as const) {
  test(`library: ${name}`, async ({ page }, info) => {
    await probeSurface(page, info, {
      surface: name,
      open: open(qs, ready),
      regions: COMMON,
      after: async (p, size) => {
        const small = await sweepTargets(p, ".body", [".kb-card a", ".kb-card"]);
        console.log(`PHUI2-PROBE sweep ${name} ${size.width}x${size.height} ${small.length} boxes under 44: ${small.slice(0, 12).map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
        console.log(`PHUI2-PROBE overflow ${name} ${size.width}x${size.height} ${await noHorizontalOverflow(p)}`);
      },
    });
  });
}

test("library: list (Index) view, Q3 row overlap", async ({ page }, info) => {
  const ROWS = ".list-row:not(.list-row--head)";
  await probeSurface(page, info, {
    surface: "library-list",
    open: open("&view=list", ROWS),
    regions: { ...COMMON, "index rows": { sel: ROWS, all: true }, "index head": { sel: ".list-row--head" } },
    after: async (p, size) => {
      const m = await p.evaluate((sel) => {
        const els = [...document.querySelectorAll<HTMLElement>(sel)].slice(0, 30);
        const rects = els.map((e) => e.getBoundingClientRect());
        let overlaps = 0;
        let worst = 0;
        for (let i = 1; i < rects.length; i++) {
          const o = rects[i - 1].bottom - rects[i].top;
          if (o > 0.5) {
            overlaps++;
            worst = Math.max(worst, o);
          }
        }
        const heights = rects.map((r) => Math.round(r.height * 10) / 10);
        const tops = rects.map((r) => r.top);
        const strides = tops.slice(1).map((t, i) => Math.round((t - tops[i]) * 10) / 10);
        return { n: rects.length, overlaps, worst, minH: Math.min(...heights), maxH: Math.max(...heights), minStride: Math.min(...strides), maxStride: Math.max(...strides) };
      }, ROWS);
      answer(3, `web ${size.width}x${size.height} index rows n=${m.n} overlapping pairs=${m.overlaps} worst=${m.worst.toFixed(1)}px painted height ${m.minH}..${m.maxH} stride ${m.minStride}..${m.maxStride}`);
    },
  });
});

test("library probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
