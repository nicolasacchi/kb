import { test, type Page } from "@playwright/test";
import { BASE, REPO_NAME } from "./helpers";
import { FEATURE_BRANCH, FEATURE_FILE, KNOWN_FILE } from "./fixture-repo";
import { SIZES, answer, attachAggregate, cornerSamples, cornerSummary, noHorizontalOverflow, probeSurface, sweepTargets, type Region } from "./phone2-probe";

// PHUI2 unit 0b - reader probe (kb-code): the file reader, a two-pane split, the tree drawer and the rail
// sheet. Answers Q4 (do the tree rows overlap: stride 24, painted 40?) and Q15 (do corner samples hit the
// right control for the reader chrome and the sheet rail?). Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const FILE = `/r/${REPO_NAME}/${KNOWN_FILE}`;
const READER: Record<string, Region> = {
  topbar: { sel: ".kbc-topbar" },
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
  });
});

test("reader: pane2 split", async ({ page }, info) => {
  const pane2 = encodeURIComponent(`${FEATURE_FILE}@${FEATURE_BRANCH}:`);
  await probeSurface(page, info, { surface: "c-reader-pane2", open: goto(`${FILE}?pane2=${pane2}`), regions: { ...READER, "pane group": { sel: ".kbc-reader__panes" } } });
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
  });
});

test("kb-code reader probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
