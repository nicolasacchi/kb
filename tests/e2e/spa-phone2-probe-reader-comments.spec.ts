import { test, expect, type Page } from "./test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { BASE } from "./helpers";
import { SIZES, keyboard } from "./fixtures/phone2-probe";
import { ARTIFACT, cleanupPhone2, seedPhone2, type Phone2Seed } from "./fixtures/phone2-fixtures";

// PH2-TOOLS-B - the reader sheet's Comments and Versions panels on a phone (web): a one-row 44 px head, a
// per-comment strip that is one visual row, controls of at least 44 px, a composer whose Send stays inside
// the visual viewport with the soft keyboard open, and 16 px inputs. Caps come from fixtures/phone2-caps.json
// (rows owned by TOOLS-B); no literal below is a layout number a cap already carries.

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

type CapRow = {
  surface: string;
  size: string;
  keyboard: string;
  region: string;
  owner: string;
  enforced: { h?: number; w?: number } | null;
};
const CAPS = (JSON.parse(readFileSync(join(__dirname, "fixtures", "phone2-caps.json"), "utf8")) as { rows: CapRow[] }).rows.filter(
  (r) => r.owner === "TOOLS-B",
);
const capOf = (surface: string, size: { width: number; height: number }, region: string, kb = "closed") =>
  CAPS.find((r) => r.surface === surface && r.size === `${size.width}x${size.height}` && r.keyboard === kb && r.region === region)?.enforced ?? null;

const TOUCH_MIN = 44;

async function openDock(page: Page, size: { width: number; height: number }, dock: "dock-comments" | "dock-versions") {
  await page.setViewportSize(size);
  await page.goto(`${BASE}${ARTIFACT}`);
  await page.locator(".kb-ctxbar").waitFor({ state: "visible", timeout: 20_000 });
  await page.locator('[data-kb-act="inspect"]').click();
  await page.locator(".kb-pinsp").waitFor({ state: "visible", timeout: 10_000 });
  await page.locator(`.kb-pinsp [data-kb-act="${dock}"]`).click();
  await page.locator(dock === "dock-comments" ? ".comments-panel" : ".versions-panel").waitFor({ state: "visible", timeout: 10_000 });
  await page.waitForTimeout(300);
}

// Interactive boxes in a panel under 44 px (comment bodies and the CM6 surface are content, not controls).
async function smallControls(page: Page, panelSel: string) {
  return page.evaluate(
    ({ panelSel, min }) => {
      const panel = document.querySelector(panelSel);
      if (!panel) return null;
      const sel = 'button, select, input:not([type="hidden"]):not([type="file"]):not([type="checkbox"])';
      const out: string[] = [];
      for (const el of panel.querySelectorAll<HTMLElement>(sel)) {
        if (el.closest(".cp__md, .cm-editor")) continue;
        const r = el.getBoundingClientRect();
        if (r.width === 0 || r.height === 0) continue;
        if (getComputedStyle(el).visibility === "hidden") continue;
        if (r.width < min - 0.5 || r.height < min - 0.5) {
          out.push(`${el.tagName.toLowerCase()}.${[...el.classList].slice(0, 2).join(".")} ${r.width.toFixed(1)}x${r.height.toFixed(1)}`);
        }
      }
      return out;
    },
    { panelSel, min: TOUCH_MIN },
  );
}

for (const size of SIZES) {
  test.describe(`${size.width}x${size.height}`, () => {
    test("comments: a one-row head within its cap, 44 px controls, one-row strips", async ({ page }) => {
      await openDock(page, size, "dock-comments");
      const head = await page.locator(".comments-panel .cp__head").evaluate((e) => e.getBoundingClientRect().height);
      const cap = capOf("reader-comments", size, "comments head");
      expect(cap, "comments head cap exists").not.toBeNull();
      expect(head).toBeLessThanOrEqual(cap!.h!);
      expect(head).toBeLessThanOrEqual(TOUCH_MIN);
      await expect(page.locator(".comments-panel .cp__head--phone")).toHaveCount(1);
      expect(await smallControls(page, ".comments-panel")).toEqual([]);

      const strips = await page.locator(".cp__row-actions--phone").evaluateAll((els) =>
        els.map((s) => [...s.children].map((c) => c.getBoundingClientRect().y)),
      );
      expect(strips.length, "seeded comments render").toBeGreaterThan(0);
      for (const ys of strips) {
        expect(ys.length).toBeGreaterThanOrEqual(3);
        expect(Math.max(...ys) - Math.min(...ys)).toBeLessThanOrEqual(1);
      }
      expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);
    });

    test("comments: the format row and the tags input keep 44 px cells and 16 px text", async ({ page }) => {
      await openDock(page, size, "dock-comments");
      await page.locator('.cp__file-scope [data-cp-act="format"]').click();
      await expect(page.locator(".cp__file-scope .cme__toolbar--phone")).toBeVisible();
      const row = await page.locator(".cp__file-scope .cp__editor-head--phone").evaluate((e) => ({
        scrolls: e.scrollWidth >= e.clientWidth,
        ys: [...e.querySelectorAll("button")].map((b) => b.getBoundingClientRect().y),
        hs: [...e.querySelectorAll("button")].map((b) => b.getBoundingClientRect().height),
      }));
      expect(row.scrolls).toBe(true);
      expect(Math.max(...row.ys) - Math.min(...row.ys)).toBeLessThanOrEqual(1);
      for (const h of row.hs) expect(h).toBeGreaterThanOrEqual(TOUCH_MIN - 0.5);
      await page.locator('.cp__file-scope [data-cp-act="private"]').click();
      const fs = await page.locator(".cp__file-scope .cp__compose-tags").evaluate((e) => parseFloat(getComputedStyle(e).fontSize));
      expect(fs).toBeGreaterThanOrEqual(16);
    });

    test("versions: no title, a 44 px head within its cap, 44 px controls, a 16 px date input", async ({ page }) => {
      await openDock(page, size, "dock-versions");
      await expect(page.locator(".versions-panel .vp__head")).not.toContainText("Versions");
      const head = await page.locator(".versions-panel .vp__head").evaluate((e) => e.getBoundingClientRect().height);
      const cap = capOf("reader-versions", size, "versions head");
      expect(cap, "versions head cap exists").not.toBeNull();
      expect(head).toBeLessThanOrEqual(cap!.h!);
      expect(head).toBeLessThanOrEqual(TOUCH_MIN);
      const seg = await page.locator('.versions-panel .vp__toggle [data-cp-act]').evaluateAll((els) =>
        els.map((e) => [e.getBoundingClientRect().width, e.getBoundingClientRect().height]),
      );
      expect(seg).toHaveLength(3);
      for (const [w, h] of seg) {
        expect(w).toBeGreaterThanOrEqual(TOUCH_MIN - 0.5);
        expect(h).toBeGreaterThanOrEqual(TOUCH_MIN - 0.5);
      }
      const clock = page.locator('.versions-panel [data-cp-act="open-as-of"]');
      if (await clock.count()) {
        await clock.click();
        const fs = await page.locator(".versions-panel .vp__openas-in").evaluate((e) => parseFloat(getComputedStyle(e).fontSize));
        expect(fs).toBeGreaterThanOrEqual(16);
      }
      expect(await smallControls(page, ".versions-panel")).toEqual([]);
    });
  });
}

for (const vvh of [480, 440]) {
  test(`390x760 with the keyboard at vvh ${vvh}: Send is fully inside the visual viewport and tappable`, async ({ page }) => {
    const size = SIZES[0];
    await openDock(page, size, "dock-comments");
    await page.locator(".cp__file-scope .cm-content").first().click();
    await keyboard(page, size.width, size.height, vvh);
    const send = page.locator('.cp__file-scope [data-cp-act="send"]');
    await expect(send).toBeVisible();
    const box = (await send.boundingBox())!;
    expect(box.y).toBeGreaterThanOrEqual(0);
    expect(box.y + box.height).toBeLessThanOrEqual(vvh + 0.5);
    expect(box.x + box.width).toBeLessThanOrEqual(size.width + 0.5);
    const hit = await send.evaluate((e) => {
      const r = e.getBoundingClientRect();
      const top = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      return !!top && (top === e || e.contains(top));
    });
    expect(hit, "nothing covers Send").toBe(true);
  });
}
