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

    // Action labels collapse to icons on a phone (tooltip carries meaning).
    await expect(
      page.locator('[data-kb-act="share"] .kb-ctxbar__lbl'),
    ).toBeHidden();

    // Immersive mode hides all chrome; Esc restores it.
    const toggle = page.locator(".kb-immersive-toggle");
    await expect(toggle).toBeVisible();
    await toggle.click();
    await expect(page.locator("body.kb-immersive")).toHaveCount(1);
    await expect(page.locator(".kb-head")).toBeHidden();

    await page.keyboard.press("Escape");
    await expect(page.locator("body.kb-immersive")).toHaveCount(0);
    await expect(page.locator(".kb-head")).toBeVisible();
  });

});

test.describe("mobile library landing (OL L6)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("reader strip at 390: crumb and position label give way, More inside the viewport", async ({ page }) => {
    await page.goto(`${base()}${ARTIFACT}`);
    const more = page.locator('[data-kb-act="more"]');
    await expect(more).toBeVisible();
    const b = (await more.boundingBox())!;
    expect(b.x + b.width).toBeLessThanOrEqual(390.5);
    await expect(page.locator(".kb-ctxbar__crumb")).toBeHidden();
    await expect(page.locator(".kb-ctxbar__pos")).toBeHidden();
    await expect(page.locator('[data-kb-act="inspect"]')).toBeAttached();
  });

  test("reader strip at 600: crumb visible, >=48px, ellipsized; position label on one line", async ({ page }) => {
    await page.setViewportSize({ width: 600, height: 844 });
    await page.goto(`${base()}${ARTIFACT}`);
    const crumb = page.locator(".kb-ctxbar__crumb");
    await expect(crumb).toBeVisible();
    expect((await crumb.boundingBox())!.width).toBeGreaterThanOrEqual(47.5);
    const css = await crumb.evaluate((el) => {
      const c = getComputedStyle(el);
      return [c.overflow, c.textOverflow, c.whiteSpace];
    });
    expect(css).toEqual(["hidden", "ellipsis", "nowrap"]);
    const pos = page.locator(".kb-ctxbar__pos");
    await expect(pos).toBeVisible();
    const lh = await pos.evaluate((el) => parseFloat(getComputedStyle(el).lineHeight) || 14);
    expect((await pos.boundingBox())!.height).toBeLessThan(lh * 1.6);
  });
});
