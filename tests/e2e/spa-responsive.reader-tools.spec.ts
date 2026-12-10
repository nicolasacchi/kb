import { test, expect } from "@playwright/test";
import { BASE } from "./helpers";
import { ARTIFACT, expectNoHorizontalScroll, seedHeaderPills, unseedHeaderPills, type HeaderSeed } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - split out of spa-responsive.spec.ts (a pure move: same titles, same assertions) so
// the phone units that own the reader tools sheet edit a file of their own. See spa-responsive.spec.ts for the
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

  // invariant:30
  test("reading view: ONE reader-tools button raises one sheet; panels switch inside it", async ({
    page,
  }) => {
    await page.goto(`${base()}${ARTIFACT}`);
    await expect(page.locator(".kb-ctxbar")).toBeVisible();

    // v0.23 — exactly ONE reader-verb --mobile toggle survives (reader tools);
    // the standalone comments/versions mobile toggles were removed.
    await expect(page.locator('[data-kb-act="inspect"]')).toBeVisible();
    // PH2-BAR: the bar's Comment icon (one tap to the sheet's comments tab) is the
    // one comments entry; the standalone panel toggles stay gone.
    await expect(page.locator('.kb-ctxbar [data-kb-act="comments"]')).toHaveCount(1);
    await expect(page.locator('[data-kb-act="versions"]')).toHaveCount(0);

    const detail = page.locator(".detail");
    const sheet = page.locator(".kb-pinsp");
    // Closed: the sheet is mounted but inert (translated offscreen + hidden).
    await expect(detail).not.toHaveClass(/detail--inspector-open/);
    await expect(sheet).toBeHidden();

    // Tapping the single button raises the sheet with its full merged rail.
    await page.locator('[data-kb-act="inspect"]').click();
    await expect(detail).toHaveClass(/detail--inspector-open/);
    await expect(sheet).toBeVisible();
    await expect(sheet.locator(".kb-pinsp__icons")).toBeVisible();

    // Regression guard for the pre-v0.23 "railless dead-end": switching to
    // versions from INSIDE the sheet (the always-present dock-versions rail
    // icon) must KEEP the sheet open with its rail — the old mobile CSS
    // dissolved the rail and split the panel into its own railless sheet.
    await sheet.locator('[data-kb-act="dock-versions"]').click();
    await expect(detail).toHaveClass(/detail--inspector-open/);
    await expect(sheet).toBeVisible();
    await expect(sheet.locator(".kb-pinsp__icons")).toBeVisible();
    await expect(sheet.locator(".versions-panel")).toBeVisible();

    // Esc closes the whole sheet.
    await page.keyboard.press("Escape");
    await expect(detail).not.toHaveClass(/detail--inspector-open/);
    await expect(sheet).toBeHidden();

    // Re-open, then dismiss via a scrim tap. The scrim sits UNDER the sheet
    // (--z-scrim < --z-drawer), so its tappable area is the strip ABOVE the
    // sheet — click near the top, not the covered centre.
    await page.locator('[data-kb-act="inspect"]').click();
    await expect(sheet).toBeVisible();
    await page.locator(".kb-pinsp-scrim").click({ position: { x: 195, y: 24 } });
    await expect(detail).not.toHaveClass(/detail--inspector-open/);
    await expect(sheet).toBeHidden();

    await expectNoHorizontalScroll(page);
  });

});
