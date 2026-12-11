import { test, expect } from "@playwright/test";
import { BASE } from "./helpers";
import { ARTIFACT, expectNoHorizontalScroll, seedHeaderPills, unseedHeaderPills, type HeaderSeed } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - split out of spa-responsive.spec.ts (a pure move: same titles, same assertions) so
// the phone units that own the reader title bar and strips edit a file of their own. See spa-responsive.spec.ts for the
// selector guide of the whole group.

const base = () => BASE;

test.describe("mobile layout", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  let seeded: HeaderSeed | null = null;

  test.beforeAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    seeded = await seedHeaderPills(request);
    await request.dispose();
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    await unseedHeaderPills(request, seeded);
    await request.dispose();
  });

  test("reading view: icon-only context bar + immersive full-screen toggle", async ({
    page,
  }) => {
    await page.goto(`${base()}${ARTIFACT}`);
    await expect(page.locator(".kb-ctxbar")).toBeVisible();
    await expectNoHorizontalScroll(page);

    // PH2-BAR: the phone bar is icons only; Share lives in the More sheet.
    await expect(page.locator('.kb-ctxbar [data-kb-act="share"]')).toHaveCount(0);
    await expect(page.locator(".kb-ctxbar .kb-ctxbar__lbl")).toHaveCount(0);

    // Immersive mode hides all chrome; Esc restores it.
    // PH2-TOOLS-A: the floating control exists only while immersive; entering is the bar's icon.
    const toggle = page.locator(".kb-immersive-toggle");
    await expect(toggle).toHaveCount(0);
    await page.locator('.kb-ctxbar [data-kb-act="fullscreen"]').click();
    await expect(toggle).toBeVisible();
    await expect(page.locator("body.kb-immersive")).toHaveCount(1);
    await expect(page.locator(".kb-head")).toBeHidden();

    await page.keyboard.press("Escape");
    await expect(page.locator("body.kb-immersive")).toHaveCount(0);
    await expect(page.locator(".kb-head")).toBeVisible();
  });

});

test.describe("mobile library landing (OL L6)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("reader strip at 390: the title bar, More inside the viewport, no crumb or position label", async ({ page }) => {
    await page.goto(`${base()}${ARTIFACT}`);
    const more = page.locator('[data-kb-act="more"]');
    await expect(more).toBeVisible();
    const b = (await more.boundingBox())!;
    expect(b.x + b.width).toBeLessThanOrEqual(390.5);
    await expect(page.locator(".kb-ctxbar__crumb")).toHaveCount(0);
    await expect(page.locator(".kb-ctxbar__pos")).toHaveCount(0);
    await expect(page.locator(".kb-ctxbar__title")).toBeVisible();
    await expect(page.locator('[data-kb-act="inspect"]')).toBeAttached();
  });

  test("reader strip at 600: still the one 44 px title bar (the crumb gave way, the title ellipsizes)", async ({ page }) => {
    await page.setViewportSize({ width: 600, height: 844 });
    await page.goto(`${base()}${ARTIFACT}`);
    const title = page.locator(".kb-ctxbar__title");
    await expect(title).toBeVisible();
    await expect(page.locator(".kb-ctxbar__crumb")).toHaveCount(0);
    await expect(page.locator(".kb-ctxbar__pos")).toHaveCount(0);
    const css = await title.evaluate((el) => {
      const c = getComputedStyle(el);
      return [c.overflow, c.textOverflow, c.whiteSpace];
    });
    expect(css).toEqual(["hidden", "ellipsis", "nowrap"]);
    expect((await page.locator(".kb-ctxbar").boundingBox())!.height).toBeCloseTo(44, 0);
  });
});
