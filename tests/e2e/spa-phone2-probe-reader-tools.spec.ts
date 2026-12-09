import { test, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { SIZES, answer, attachAggregate, cornerSamples, cornerSummary, probeSurface, sweepTargets, type Region } from "./fixtures/phone2-probe";
import { ARTIFACT, cleanupPhone2, seedPhone2, type Phone2Seed } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - reader tools sheet, comments and versions probe (web). Answers Q11 (are comments
// reachable with no active review? is the Desk pill visible at 390?) and Q15 for the sheet rail.
// Measurement only. Comments are seeded through the public API and resolved in afterAll.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

let seed: Phone2Seed | null = null;
test.beforeAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  seed = await seedPhone2(request).catch(() => null);
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  await cleanupPhone2(request, seed);
  await request.dispose();
});

const SHEET: Record<string, Region> = {
  sheet: { sel: ".kb-pinsp" },
  "sheet head": { sel: ".kb-pinsp__sheet-head" },
  "rail icons": { sel: ".kb-pinsp__icons" },
  "rail buttons": { sel: ".kb-pinsp__icons button, .kb-pinsp [data-kb-act^=dock-]", all: true },
  "sheet body": { sel: ".kb-pinsp__body, .kb-pinsp > :last-child" },
  scrim: { sel: ".kb-pinsp-scrim" },
  "comments panel": { sel: ".comments-panel" },
  "comments head": { sel: ".cp__head" },
  "comment composer": { sel: ".cp__compose" },
  "composer actions": { sel: ".cp__compose-actions" },
  "versions panel": { sel: ".versions-panel" },
  "versions head": { sel: ".vp__head" },
};

async function openSheet(page: Page, dock?: "dock-comments" | "dock-versions"): Promise<void> {
  await page.goto(`${BASE}${ARTIFACT}`);
  await page.locator(".kb-ctxbar").waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
  await page.locator('[data-kb-act="inspect"]').click().catch(() => undefined);
  await page.locator(".kb-pinsp").waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
  if (dock) await page.locator(`.kb-pinsp [data-kb-act="${dock}"]`).click().catch(() => undefined);
  await page.waitForTimeout(400);
}

test("reader tools: sheet open (About)", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "reader-sheet",
    open: (p) => openSheet(p),
    regions: SHEET,
    after: async (p, size) => {
      const sz = `${size.width}x${size.height}`;
      answer(15, `web ${sz} sheet rail corners: ${cornerSummary(await cornerSamples(p, ".kb-pinsp__icons button"))}`);
      const small = await sweepTargets(p, ".kb-pinsp");
      console.log(`PHUI2-PROBE sweep reader-sheet ${sz} ${small.length} boxes under 44: ${small.map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
    },
  });
});

test("reader tools: comments panel with the keyboard", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "reader-comments",
    open: (p) => openSheet(p, "dock-comments"),
    regions: SHEET,
    keyboard: true,
    beforeKeyboard: async (p) => {
      await p.locator(".cp__compose textarea, .cp__compose .cm-content").first().focus().catch(() => undefined);
    },
  });
});

test("reader tools: versions panel", async ({ page }, info) => {
  await probeSurface(page, info, { surface: "reader-versions", open: (p) => openSheet(p, "dock-versions"), regions: SHEET });
});

// Q11. With no review active, are comments reachable on the phone, and is the Desk pill visible at 390?
test("Q11: comments reachability and the Desk pill", async ({ page }) => {
  await page.goto(`${BASE}${ARTIFACT}`);
  await page.locator(".kb-ctxbar").waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
  const before = await page.evaluate(() => {
    const vis = (sel: string) => {
      const e = document.querySelector(sel);
      if (!e) return false;
      const r = e.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== "hidden";
    };
    const box = (sel: string) => {
      const e = document.querySelector(sel);
      if (!e) return null;
      const r = e.getBoundingClientRect();
      return `${Math.round(r.x)},${Math.round(r.y)} ${Math.round(r.width)}x${Math.round(r.height)}`;
    };
    return {
      annotate: vis('[data-kb-act="annotate"]'),
      standaloneComments: document.querySelectorAll('[data-kb-act="comments"]').length,
      inspect: vis('[data-kb-act="inspect"]'),
      desk: vis(".kb-desk"),
      deskBox: box(".kb-desk"),
      deskWrap: box(".kb-desk-wrap"),
    };
  });
  await page.locator('[data-kb-act="inspect"]').click().catch(() => undefined);
  await page.locator(".kb-pinsp").waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
  const dock = page.locator('.kb-pinsp [data-kb-act="dock-comments"]');
  const dockVisible = await dock.isVisible().catch(() => false);
  await dock.click().catch(() => undefined);
  await page.waitForTimeout(400);
  const panel = await page.locator(".comments-panel").isVisible().catch(() => false);
  const cards = await page.locator(".comments-panel [data-comment-id], .comments-panel .cp__card, .comments-panel li").count().catch(() => 0);
  answer(
    11,
    `web 390x760 no review active: annotate button visible=${before.annotate}, standalone comments toggle count=${before.standaloneComments}, reader-tools button visible=${before.inspect}, dock-comments in sheet visible=${dockVisible}, comments panel visible after tap=${panel} (cards ${cards}, seeded ${seed?.commentIds.length ?? "null"}) | Desk pill visible=${before.desk} box=${before.deskBox} wrap=${before.deskWrap}`,
  );
});

test("reader tools probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
