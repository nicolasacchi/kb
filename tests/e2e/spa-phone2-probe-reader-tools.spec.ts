import { test, expect, type Page } from "./test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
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

/**
 * The sheet has slid in: no transition runs in it, and two readings of its boxes six frames apart are equal.
 * Without a sheet there is nothing to wait for, and the caller's reading says so.
 */
async function sheetSettled(page: Page): Promise<void> {
  // Not waitForFunction: it does not await an async predicate, so the pending promise would pass as true.
  await expect
    .poll(
      () =>
        page.evaluate(async () => {
          const sheet = document.querySelector(".kb-pinsp");
          if (!sheet) return true;
          const read = () =>
            JSON.stringify(
              [sheet, ...sheet.querySelectorAll("*")].map((e) => {
                const r = e.getBoundingClientRect();
                return [r.x, r.y, r.width, r.height];
              }),
            );
          const before = read();
          for (let i = 0; i < 6; i++) await new Promise((r) => requestAnimationFrame(r));
          const moving = sheet
            .getAnimations({ subtree: true })
            .some((a) => a.playState === "running" && a.effect?.getComputedTiming().endTime !== Infinity);
          return !moving && read() === before;
        }),
      { message: "the reader sheet never came to rest", timeout: 10_000 },
    )
    .toBe(true);
}

async function openSheet(page: Page, dock?: "dock-comments" | "dock-versions"): Promise<void> {
  await page.goto(`${BASE}${ARTIFACT}`);
  await page.locator(".kb-ctxbar").waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
  await page.locator('[data-kb-act="inspect"]').click().catch(() => undefined);
  await page.locator(".kb-pinsp").waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
  if (dock) {
    await page.locator(`.kb-pinsp [data-kb-act="${dock}"]`).click().catch(() => undefined);
    const panel = dock === "dock-comments" ? ".comments-panel" : ".versions-panel";
    await page.locator(panel).waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
  }
  await sheetSettled(page);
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
      // With no text selected the panel's only editor is the file-scope composer; `.cp__compose` needs an anchor.
      await p.locator(".cp__file-scope .cm-content").first().focus().catch(() => undefined);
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
  await page.locator(".comments-panel").waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
  const card = page.locator(".comments-panel [data-comment-id], .comments-panel .cp__card, .comments-panel li");
  if (seed?.commentIds.length) await card.first().waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
  const panel = await page.locator(".comments-panel").isVisible().catch(() => false);
  const cards = await card.count().catch(() => 0);
  answer(
    11,
    `web 390x760 no review active: annotate button visible=${before.annotate}, standalone comments toggle count=${before.standaloneComments}, reader-tools button visible=${before.inspect}, dock-comments in sheet visible=${dockVisible}, comments panel visible after tap=${panel} (cards ${cards}, seeded ${seed?.commentIds.length ?? "null"}) | Desk pill visible=${before.desk} box=${before.deskBox} wrap=${before.deskWrap}`,
  );
});

// PH2-TOOLS-A - the sheet, rail and immersive control against the caps in phone2-caps.json (owner TOOLS-A).
type CapRow = { surface: string; size: string; keyboard: string; region: string; owner: string; enforced: { h?: number; w?: number } | null };
const CAPS = (JSON.parse(readFileSync(join(__dirname, "fixtures", "phone2-caps.json"), "utf8")) as { rows: CapRow[] }).rows.filter(
  (r) => r.owner === "TOOLS-A" && r.surface === "reader-sheet" && r.keyboard === "closed",
);
const capOf = (size: { width: number; height: number }, region: string) =>
  CAPS.find((r) => r.size === `${size.width}x${size.height}` && r.region === region)?.enforced ?? null;

test.describe("PH2-TOOLS-A caps", () => {
  for (const size of SIZES) {
    test(`${size.width}x${size.height}: half sheet, a handle and six 44 px tabs, no FAB at rest, no shelf`, async ({ page }) => {
      await page.setViewportSize(size);
      await openSheet(page);
      const m = await page.evaluate(() => {
        const box = (sel: string) => {
          const e = document.querySelector<HTMLElement>(sel);
          if (!e) return null;
          const r = e.getBoundingClientRect();
          return { h: r.height, w: r.width };
        };
        return {
          sheet: box(".kb-pinsp"),
          icons: box(".kb-pinsp__icons"),
          body: box(".kb-pinsp__body"),
          handle: box(".kb-pinsp .kb-panel__handle"),
          tabs: [...document.querySelectorAll<HTMLElement>(".kb-pinsp__icons button")].map((b) => b.getBoundingClientRect().height),
          fab: document.querySelectorAll(".kb-immersive-toggle").length,
          shelf: getComputedStyle(document.querySelector(".detail__main")!).paddingBottom,
          scrollW: document.documentElement.scrollWidth - document.documentElement.clientWidth,
        };
      });
      expect(m.handle!.h).toBeGreaterThanOrEqual(44);
      expect(m.fab).toBe(0);
      expect(m.shelf).toBe("0px");
      expect(m.sheet!.h).toBeLessThanOrEqual(size.height * 0.53);
      expect(m.sheet!.h).toBeLessThanOrEqual(capOf(size, "sheet")!.h!);
      expect(m.icons!.h).toBeLessThanOrEqual(capOf(size, "rail icons")!.h!);
      expect(m.body!.h).toBeLessThanOrEqual(capOf(size, "sheet body")!.h!);
      expect(m.tabs).toHaveLength(6);
      for (const h of m.tabs) expect(h).toBeGreaterThanOrEqual(capOf(size, "rail buttons")!.h!);
      expect(m.scrollW).toBeLessThanOrEqual(0);
    });
  }

  test("390x760: the open tab says its name, at 14 px and whole", async ({ page }) => {
    await page.setViewportSize(SIZES[0]);
    await openSheet(page);
    const open = page.locator('.kb-pinsp__icons [aria-selected="true"]');
    await expect(open).toHaveText("About");
    await expect(page.locator("[data-kb-itab]")).toHaveCount(4);
    for (const [sel, name] of [['[data-kb-act="dock-versions"]', "Versions"], ['[data-kb-itab="links"]', "Links"]]) {
      await page.locator(`.kb-pinsp ${sel}`).click();
      await expect(open).toHaveText(name);
      const label = await open.locator(".kb-panel__tab-label").evaluate((e) => ({
        size: getComputedStyle(e).fontSize,
        cut: e.scrollWidth - e.clientWidth,
      }));
      expect(label.size).toBe("14px");
      expect(label.cut).toBeLessThanOrEqual(0);
    }
  });

  test("390x760: full screen control exists only while immersive, 44 px, and the shelf stays 0", async ({ page }) => {
    await page.setViewportSize(SIZES[0]);
    await page.goto(`${BASE}${ARTIFACT}`);
    await page.locator(".kb-ctxbar").waitFor({ state: "visible", timeout: 20_000 });
    await expect(page.locator(".kb-immersive-toggle")).toHaveCount(0);
    await page.locator('.kb-ctxbar [data-kb-act="fullscreen"]').click();
    const fab = page.locator(".kb-immersive-toggle");
    await expect(fab).toBeVisible();
    const b = (await fab.boundingBox())!;
    expect(b.width).toBeGreaterThanOrEqual(44);
    expect(b.height).toBeGreaterThanOrEqual(44);
    expect(await page.locator(".detail__main").evaluate((e) => getComputedStyle(e).paddingBottom)).toBe("0px");
    await fab.click();
    await expect(page.locator("body.kb-immersive")).toHaveCount(0);
    await expect(page.locator(".kb-immersive-toggle")).toHaveCount(0);
  });

  test("the .pages switcher does not use the hardcoded cream", async ({ page }) => {
    await page.setViewportSize(SIZES[0]);
    await page.goto(`${BASE}${ARTIFACT}`);
    await page.evaluate(() => {
      const d = document.createElement("div");
      d.className = "pages";
      d.id = "probe-pages";
      document.body.appendChild(d);
    });
    const bg = await page.locator("#probe-pages").evaluate((e) => getComputedStyle(e).backgroundColor);
    expect(bg).not.toMatch(/^rgba\(253, 246, 227/);
  });
});

test("reader tools probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
