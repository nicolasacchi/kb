import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { BASE } from "./helpers";
import {
  SIZES,
  attachAggregate,
  boxOf,
  noHorizontalOverflow,
  probeSurface,
  sizeLabel,
  sweepTargets,
  type Region,
  type Row,
  type Size,
} from "./fixtures/phone2-probe";
import { cleanupPhone2, seedPhone2, type Phone2Seed } from "./fixtures/phone2-fixtures";

// PH2-SESB - the slates list and board on a phone. The two surfaces ENFORCE the caps their rows own in
// `fixtures/phone2-caps.json` (owner SES-B, field `enforced`), the 44 px target sweep, no horizontal
// overflow, the one-row Now band, and that the composer's primary stays on screen with the soft keyboard up.
// (These cases lived in spa-phone2-probe-sessions.spec.ts as measurement only until this unit.)

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });
test.setTimeout(240_000);

type CapRow = { surface: string; size: string; keyboard: string; region: string; owner: string; enforced: { h?: number; w?: number; y?: number } | null };
const CAPS = (JSON.parse(readFileSync(join(__dirname, "fixtures", "phone2-caps.json"), "utf8")).rows as CapRow[]).filter(
  (r) => r.owner === "SES-B",
);

/** Every SES-B cap row of `surface` at `size` whose region was measured must hold (a region that is absent is not a breach). */
function assertCaps(rows: Row[], surface: string, size: Size): void {
  for (const c of CAPS.filter((r) => r.surface === surface && r.size === sizeLabel(size) && r.keyboard === "closed")) {
    if (!c.enforced) continue;
    const r = rows.find((x) => x.surface === surface && x.size === c.size && x.keyboard === "closed" && x.region === c.region);
    const boxes = r?.boxes && r.boxes.length > 0 ? r.boxes : r?.box ? [r.box] : [];
    for (const b of boxes) {
      if (c.enforced.h !== undefined) expect.soft(b.h, `${surface} ${c.size} ${c.region} height`).toBeLessThanOrEqual(c.enforced.h);
      if (c.enforced.w !== undefined) expect.soft(b.w, `${surface} ${c.size} ${c.region} width`).toBeLessThanOrEqual(c.enforced.w);
    }
  }
}

let seed: Phone2Seed | null = null;
test.beforeAll(async ({ playwright }) => {
  test.setTimeout(120_000);
  const request = await playwright.request.newContext();
  seed = await seedPhone2(request).catch(() => null);
  console.log(`PHUI2-PROBE seed slates: slate=${seed?.slate ? seed.slate.kinds.join("+") : "null"} missing=${seed?.missing.join(",") || "none"}`);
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

test("slates: list", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "slates",
    open: goto("/slates", ".slates-view"),
    regions: {
      spine: { sel: ".kb-head" },
      page: { sel: ".slates-view" },
      // The slug label of each row (the whole link is a 44 px target; the label is what the cap measures).
      rows: { sel: ".slates-row__slug", all: true },
    },
    after: async (p, size, rs) => {
      const sz = sizeLabel(size);
      const small = await sweepTargets(p, ".slates-view");
      console.log(`PHUI2-PROBE sweep slates ${sz} ${small.length} boxes under 44: ${small.slice(0, 12).map((x) => `${x.sel} ${x.w}x${x.h}`).join("; ") || "none"}`);
      expect(small, `${sz} targets under 44 px`).toEqual([]);
      const over = await noHorizontalOverflow(p);
      expect(over, `${sz} horizontal overflow`).toBeLessThanOrEqual(0);
      assertCaps(rs, "slates", size);
    },
  });
});

const BOARD: Record<string, Region> = {
  spine: { sel: ".kb-head" },
  "now band": { sel: '[role="status"]' },
  "now bar": { sel: ".slate-now__bar" },
  columns: { sel: ".slate-board__cols", all: true },
  lanes: { sel: ".slate-lane", all: true },
  cards: { sel: ".slate-card, .slate-board__cols li, .slate-board__cols article", all: true },
};

test("slates: board", async ({ page }, info) => {
  const slug = seed?.slate?.slug ?? "phone2-no-slate";
  await probeSurface(page, info, {
    surface: "slate-board",
    open: goto(`/slates/${slug}`, ".slate-board__cols"),
    regions: BOARD,
    after: async (p, size, rs) => {
      const sz = sizeLabel(size);
      if (!seed?.slate) return;
      // One 44 px Now row: filter, history, post (no swimlanes on a phone).
      const bar = boxOf(rs, "slate-board", size, "now bar");
      expect(bar, `${sz} now bar exists`).not.toBeNull();
      expect(bar!.h, `${sz} now bar is one 44 px row`).toBeLessThanOrEqual(44.5);
      await expect(p.locator('.slate-now__bar [data-act="swimlanes"]')).toHaveCount(0);
      expect(await p.locator(".slate-now__bar button").count()).toBe(3);
      // No emoji glyph from the slate glyph tables in phone chrome.
      const glyphs = await p.evaluate(() => document.querySelectorAll(".slate-now [aria-hidden='true'], .slate-card__glyph, .slate-card__badge [aria-hidden='true']").length);
      const emoji = await p.evaluate(() => /\p{Extended_Pictographic}/u.test(document.querySelector(".slate-board")?.textContent ?? ""));
      console.log(`PHUI2-PROBE slates glyph spans ${sz} ${glyphs} emoji-in-board ${emoji}`);
      expect(emoji, `${sz} no emoji glyph in the board`).toBe(false);
      // Every target is at least 44 px; inline ref chips and (was #n) links read as prose.
      const small = await sweepTargets(p, ".slate-board", [".slate-ref", ".slate-card__was"]);
      console.log(`PHUI2-PROBE sweep slate-board ${sz} ${small.length} boxes under 44: ${small.slice(0, 12).map((x) => `${x.sel} ${x.w}x${x.h}`).join("; ") || "none"}`);
      expect(small, `${sz} targets under 44 px`).toEqual([]);
      const over = await noHorizontalOverflow(p);
      expect(over, `${sz} horizontal overflow`).toBeLessThanOrEqual(0);
      // The 96 px bottom padding stays (kept on purpose): report how far the last card clears the tab bar.
      const clear = await p.evaluate(() => {
        window.scrollTo(0, document.documentElement.scrollHeight);
        const cards = [...document.querySelectorAll(".slate-card")].filter((c) => (c as HTMLElement).offsetParent);
        const last = cards[cards.length - 1]?.getBoundingClientRect();
        const bar = document.querySelector(".kb-tabbar")?.getBoundingClientRect();
        window.scrollTo(0, 0);
        return last ? { lastBottom: Math.round(last.bottom), tabTop: bar ? Math.round(bar.top) : null, vh: window.innerHeight } : null;
      });
      console.log(`PHUI2-PROBE slates last-card clearance ${sz} ${JSON.stringify(clear)}`);
      // Sheets: composer and history open with 44 px targets.
      await p.locator('[data-act="compose"]').click();
      await p.locator(".kb-sheet--slim #slate-composer").waitFor({ state: "visible" });
      const cs = await sweepTargets(p, ".kb-sheet", [".kb-sheet__handle"]);
      expect(cs, `${sz} composer sheet targets under 44 px`).toEqual([]);
      await p.keyboard.press("Escape");
      await p.locator('[data-act="history"]').click();
      await p.locator(".kb-sheet--slim #slate-history").waitFor({ state: "visible" });
      const hs = await sweepTargets(p, ".kb-sheet", [".kb-sheet__handle"]);
      expect(hs, `${sz} history sheet targets under 44 px`).toEqual([]);
      await p.keyboard.press("Escape");
      assertCaps(rs, "slate-board", size);
    },
  });
});

test("slates: composer primary stays on screen with the keyboard up", async ({ page }, info) => {
  const slug = seed?.slate?.slug ?? "phone2-no-slate";
  const rows = await probeSurface(page, info, {
    surface: "slate-composer",
    open: goto(`/slates/${slug}`, ".slate-board__cols"),
    sizes: [SIZES[0]],
    keyboard: true,
    regions: { primary: { sel: ".slate-composer__go" }, sheet: { sel: ".kb-sheet" } },
    beforeKeyboard: async (p) => {
      if (!seed?.slate) return;
      await p.locator('[data-act="compose"]').click();
      await p.locator(".slate-composer__line").focus();
    },
  });
  if (!seed?.slate) return;
  for (const r of rows.filter((x) => x.keyboard !== "closed" && x.region === "primary")) {
    const vvh = Number(r.keyboard.replace("vvh", ""));
    expect(r.box, `${r.keyboard} primary exists`).not.toBeNull();
    expect(r.box!.y + r.box!.h, `${r.keyboard} primary bottom inside the visible viewport`).toBeLessThanOrEqual(vvh + 0.5);
    expect(r.box!.y, `${r.keyboard} primary top on screen`).toBeGreaterThanOrEqual(0);
  }
});

test("slates probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
