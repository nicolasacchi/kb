import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { BASE, REPO_NAME } from "./helpers";
import { FEATURE_BRANCH, FEATURE_FILE, KNOWN_FILE } from "./fixture-repo";
import { SIZES, answer, attachAggregate, cornerSamples, cornerSummary, noHorizontalOverflow, probeSurface, sweepTargets, type Region, type Row, type Size } from "./phone2-probe";

// PHUI2 unit 0b - reader probe (kb-code): the file reader, a two-pane split, the tree drawer and the rail
// sheet. Answers Q4 (do the tree rows overlap: stride 24, painted 40?) and Q15 (do corner samples hit the
// right control for the reader chrome and the sheet rail?). Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

// PH2CREADA: the CREAD-A rows of phone2-caps.json become assertions. Only CHROME rows (a header, a button,
// a tab, a sheet head) are held at `enforced`: the area rows (code view, panes, sheet, scrim) are what the
// chrome savings give back, so a taller code view is the point, not a regression.
type CapRow = { surface: string; size: string; region: string; owner: string; enforced: { h?: number; w?: number } | null };
const CAPS: CapRow[] = (JSON.parse(readFileSync(resolve(__dirname, "phone2-caps.json"), "utf8")) as { rows: CapRow[] }).rows;
const CHROME = new Set(["burger", "inspector toggle", "pane header", "sheet head", "rail tabs"]);
function holdChrome(rows: Row[], surface: string, size: Size): void {
  const sz = `${size.width}x${size.height}`;
  for (const cap of CAPS.filter((c) => c.surface === surface && c.size === sz && c.owner === "CREAD-A" && CHROME.has(c.region) && c.enforced)) {
    const row = rows.find((r) => r.surface === surface && r.size === sz && r.keyboard === "closed" && r.region === cap.region);
    const boxes = row?.boxes ?? (row?.box ? [row.box] : []);
    for (const b of boxes) {
      if (cap.enforced?.h !== undefined) expect(b.h, `${surface} ${sz} ${cap.region} h`).toBeLessThanOrEqual(cap.enforced.h);
      if (cap.enforced?.w !== undefined) expect(b.w, `${surface} ${sz} ${cap.region} w`).toBeLessThanOrEqual(cap.enforced.w);
    }
  }
}

const FILE = `/r/${REPO_NAME}/${KNOWN_FILE}`;
const READER: Record<string, Region> = {
  topbar: { sel: ".kbc-topbar" },
  "pane header": { sel: '[data-kbc-panechrome="1"]' },
  burger: { sel: "[data-kbc-burger]" },
  "inspector toggle": { sel: "[data-kbc-inspector-toggle]" },
  "code view": { sel: ".kbc-codeview" },
  panes: { sel: ".kbc-reader__pane", all: true },
  breadcrumbs: { sel: ".kbc-breadcrumbs, [data-kbc-breadcrumbs]" },
  "sticky context": { sel: ".kbc-stickyctx, [data-kbc-sticky-context]" },
};

const goto = (path: string, ready = ".kbc-codeview") => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}${path}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};

test("reader: file", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "c-reader-file",
    open: goto(FILE),
    regions: READER,
    after: async (p, size) => {
      const sz = `${size.width}x${size.height}`;
      for (const sel of ["[data-kbc-burger]", "[data-kbc-inspector-toggle]"]) {
        answer(15, `kb-code ${sz} reader corners ${sel}: ${cornerSummary(await cornerSamples(p, sel))}`);
      }
      const small = await sweepTargets(p, ".kbc-topbar");
      console.log(`PHUI2-PROBE sweep c-reader-file ${sz} ${small.length} boxes under 44: ${small.map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
      console.log(`PHUI2-PROBE overflow c-reader-file ${sz} ${await noHorizontalOverflow(p)}`);
    },
  }).then((rows) => {
    for (const size of SIZES) holdChrome(rows, "c-reader-file", size);
  });
});

test("reader: pane2 split", async ({ page }, info) => {
  const pane2 = encodeURIComponent(`${FEATURE_FILE}@${FEATURE_BRANCH}:`);
  const rows = await probeSurface(page, info, {
    surface: "c-reader-pane2",
    open: goto(`${FILE}?pane2=${pane2}`),
    regions: { ...READER, "pane group": { sel: ".kbc-reader__panes" }, "pane 2 header": { sel: '[data-kbc-panechrome="2"]' } },
  });
  for (const size of SIZES) {
    holdChrome(rows, "c-reader-pane2", size);
    const sz = `${size.width}x${size.height}`;
    const h2 = rows.find((r) => r.size === sz && r.region === "pane 2 header" && r.keyboard === "closed")?.box?.h ?? null;
    expect(h2, `pane 2 header ${sz} is one row of at most 44`).not.toBeNull();
    expect(h2 as number).toBeLessThanOrEqual(44);
  }
});

test("reader: tree drawer, Q4 tree rows", async ({ page }, info) => {
  const ROWS = "[data-kbc-drawer] .kbc-tree__row";
  await probeSurface(page, info, {
    surface: "c-reader-tree",
    open: async (p) => {
      await goto(`/r/${REPO_NAME}`, ".kbc-topbar")(p);
      await p.locator("[data-kbc-burger]").click().catch(() => undefined);
      await p.locator("[data-kbc-drawer]").waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
      await p.waitForTimeout(400);
    },
    regions: { drawer: { sel: "[data-kbc-drawer]" }, scrim: { sel: "[data-kbc-drawer-scrim]" }, "tree head": { sel: ".kbc-tree__head" }, "tree rows": { sel: ROWS, all: true } },
    after: async (p, size) => {
      const m = await p.evaluate((sel) => {
        const rects = [...document.querySelectorAll<HTMLElement>(sel)].slice(0, 30).map((e) => e.getBoundingClientRect());
        let overlaps = 0;
        let worst = 0;
        for (let i = 1; i < rects.length; i++) {
          const o = rects[i - 1].bottom - rects[i].top;
          if (o > 0.5) {
            overlaps++;
            worst = Math.max(worst, o);
          }
        }
        const strides = rects.slice(1).map((r, i) => Math.round((r.top - rects[i].top) * 10) / 10);
        const hs = rects.map((r) => Math.round(r.height * 10) / 10);
        return { n: rects.length, overlaps, worst, minH: hs.length ? Math.min(...hs) : null, maxH: hs.length ? Math.max(...hs) : null, minStride: strides.length ? Math.min(...strides) : null, maxStride: strides.length ? Math.max(...strides) : null };
      }, ROWS);
      answer(4, `kb-code ${size.width}x${size.height} tree rows n=${m.n} overlapping pairs=${m.overlaps} worst=${m.worst.toFixed(1)}px painted height ${m.minH}..${m.maxH} stride ${m.minStride}..${m.maxStride}`);
    },
  });
});

test("reader: rail sheet, Q15 rail corners", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "c-reader-sheet",
    open: async (p) => {
      await goto(FILE)(p);
      await p.locator("[data-kbc-inspector-toggle]").click().catch(() => undefined);
      await p.locator("#kbc-reader-sheet").waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
      await p.waitForTimeout(400);
    },
    regions: { sheet: { sel: "#kbc-reader-sheet" }, "sheet head": { sel: ".kbc-inspector__sheet-head" }, "rail tabs": { sel: "#kbc-reader-sheet [data-kbc-itab]", all: true }, scrim: { sel: "[data-kbc-sheet-scrim]" } },
    after: async (p, size) => {
      const sz = `${size.width}x${size.height}`;
      answer(15, `kb-code ${sz} sheet rail corners: ${cornerSummary(await cornerSamples(p, "#kbc-reader-sheet [data-kbc-itab]"))}`);
      const small = await sweepTargets(p, "#kbc-reader-sheet");
      console.log(`PHUI2-PROBE sweep c-reader-sheet ${sz} ${small.length} boxes under 44: ${small.map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
    },
  }).then((rows) => {
    for (const size of SIZES) holdChrome(rows, "c-reader-sheet", size);
  });
});

test("kb-code reader probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
