import { test, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { SIZES, answer, attachAggregate, noHorizontalOverflow, probeSurface, sweepTargets, type Region } from "./fixtures/phone2-probe";
import { cleanupPhone2, seedPhone2, type Phone2Seed } from "./fixtures/phone2-fixtures";

// PHUI2 unit TRIAGE-B - inbox, capture sheet and ambient probe (web). Measurement only: rows for the caps
// file (owner TRIAGE-B) and the answer to Q11 (is the Desk pill drawn at 390?).

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

let seed: Phone2Seed | null = null;
test.beforeAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  seed = await seedPhone2(request).catch(() => null);
  console.log(`PHUI2-PROBE seed inbox-capture: comments=${seed?.commentIds.length ?? "null"} missing=${seed?.missing.join(",") || "none"}`);
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  await cleanupPhone2(request, seed);
  await request.dispose();
});

const goto = (path: string, ready: string) => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}${path}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};
const SPINE: Region = { sel: ".kb-head" };
const TABBAR: Region = { sel: ".kb-tabbar" };

test("inbox-capture: inbox", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "inbox",
    open: goto("/inbox", ".inbox-view"),
    regions: { spine: SPINE, page: { sel: ".inbox-view" }, head: { sel: ".inbox-view__head" }, items: { sel: ".inbox-list > li", all: true }, "tab bar": TABBAR },
    after: async (p, size) => {
      const small = await sweepTargets(p, ".inbox-view");
      console.log(`PHUI2-PROBE sweep inbox ${size.width}x${size.height} ${small.length} boxes under 44: ${small.slice(0, 12).map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
    },
  });
});

test("inbox-capture: capture sheet", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "capture-sheet",
    open: async (p) => {
      await p.goto(`${BASE}/`);
      await p.locator('.kb-head [data-kb-act="capture"]').click();
      await p.locator("[data-kb-sheet]").waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
    },
    regions: {
      dialog: { sel: "[data-kb-sheet]" },
      "dialog fields": { sel: "[data-kb-sheet] input:not([type=file]):not([type=hidden]), [data-kb-sheet] textarea, [data-kb-sheet] select", all: true },
      "dialog buttons": { sel: "[data-kb-sheet] .capture-phone button", all: true },
      "close button": { sel: ".capture-phone__x" },
    },
    keyboard: true,
    beforeKeyboard: async (p) => {
      await p.locator('[data-testid="capture-text"]').focus().catch(() => undefined);
    },
  });
});

test("inbox-capture: ambient and the Desk pill (Q11)", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "ambient",
    open: goto("/ambient", '[data-testid="ambient-view"]'),
    regions: { page: { sel: '[data-testid="ambient-view"]' }, head: { sel: ".kb-ambient__head" }, grid: { sel: ".kb-ambient__grid" }, panels: { sel: ".kb-ambient__panel", all: true } },
    after: async (p, size) => console.log(`PHUI2-PROBE overflow ambient ${size.width}x${size.height} ${await noHorizontalOverflow(p)}`),
  });
  for (const size of SIZES) {
    await page.setViewportSize(size);
    await page.goto(`${BASE}/inbox`);
    await page.waitForTimeout(800);
    const desk = await page.evaluate(() => {
      const els = [...document.querySelectorAll<HTMLElement>(".kb-desk")];
      return els.map((e) => {
        const r = e.getBoundingClientRect();
        const cs = getComputedStyle(e);
        return { w: Math.round(r.width), h: Math.round(r.height), shown: r.width > 0 && r.height > 0 && cs.visibility !== "hidden" && cs.display !== "none" };
      });
    });
    answer(11, `web ${size.width}x${size.height} .kb-desk elements=${desk.length} visible=${desk.filter((d) => d.shown).length} ${JSON.stringify(desk)}`);
  }
});

test("inbox-capture probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
