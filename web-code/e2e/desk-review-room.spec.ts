import { expect, test } from "@playwright/test";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { createReview } from "./phone2-probe";

/// DK-CODEREV-A - the desktop Room on the shared primitives. The Room's More menu is the first web-code
/// consumer of `@kb/ui/Menu`, so this spec pins its keyboard contract against the app's chord dispatcher:
/// Space on a FOCUSED item is the Menu's (never the leader), Esc closes only the menu. The icon cluster,
/// the one-row tabs/patchsets bar and the landing's chevron rows are checked too.
test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

let reviewId: number | null = null;

test.describe("desktop Room (DK-CODEREV-A)", () => {
  // beforeEach, not describe-level: REPO_DIR is only set once global-setup has run.
  test.beforeEach(() => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set — global-setup didn't run");
  });

  test.beforeAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    reviewId = await createReview(request, "desk room review");
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    if (reviewId === null) return;
    const request = await playwright.request.newContext();
    await request.delete(`${BASE}/api/reviews/${reviewId}`).catch(() => undefined);
    await request.dispose();
  });

  const room = (): string => `${BASE}/r/${REPO_NAME}/~reviews/${reviewId}`;

  test("header: icon buttons plus one More menu, every hook on one visible element", async ({ page }) => {
    await page.goto(room());
    await expect(page.locator("[data-kbc-review-title]")).toBeVisible({ timeout: 15_000 });
    await expect(page.locator(".kbc-review__action")).toHaveCount(0);
    for (const hook of [
      "data-kbc-review-back",
      "data-kbc-review-state",
      "data-kbc-review-progress",
      "data-kbc-review-work-this",
      "data-kbc-rdiff-open",
      "data-kbc-review-tour-start",
      "data-kbc-review-snapshot",
      "data-kbc-review-more",
      "data-kbc-review-verdict-bar",
      "data-kbc-review-ps-strip",
      "data-kbc-review-compare",
    ]) {
      await expect(page.locator(`[${hook}]`), hook).toHaveCount(1);
      await expect(page.locator(`[${hook}]`), hook).toBeVisible();
    }
    // Tabs (left) and the patchset strip (right) share ONE row.
    const tabs = await page.locator("[data-kbc-review-view-tabs]").boundingBox();
    const strip = await page.locator("[data-kbc-review-ps-strip]").boundingBox();
    expect(tabs && strip).toBeTruthy();
    expect(Math.abs((tabs!.y + tabs!.height / 2) - (strip!.y + strip!.height / 2))).toBeLessThan(tabs!.height);
    expect(strip!.x).toBeGreaterThan(tabs!.x + tabs!.width - 1);
    // The verdict bar sits at the right end of the title row, inside the head row.
    const titleBox = await page.locator("[data-kbc-review-title]").boundingBox();
    const verdict = await page.locator("[data-kbc-review-verdict-bar]").boundingBox();
    const headRow = await page.locator(".kbc-review__head-row").first().boundingBox();
    expect(titleBox && verdict && headRow).toBeTruthy();
    expect(verdict!.x).toBeGreaterThan(titleBox!.x + titleBox!.width - 1);
    expect(verdict!.y).toBeGreaterThanOrEqual(headRow!.y - 1);
    expect(verdict!.y + verdict!.height).toBeLessThanOrEqual(headRow!.y + headRow!.height + 1);
  });

  test("More menu: Space on the trigger of an open menu is the app's, not a chord leader (non-contract)", async ({ page }) => {
    // menuHandlesKey claims Enter/Space only with an item focused; with focus back on the trigger Space is
    // an ordinary button key. Pin the observable outcome: the Room stays put and no chord indicator shows.
    await page.goto(room());
    await expect(page.locator("[data-kbc-review-title]")).toBeVisible({ timeout: 15_000 });
    await page.locator("[data-kbc-review-more]").click();
    await expect(page.getByRole("menu")).toBeVisible();
    await page.locator("[data-kbc-review-more]").focus();
    await page.keyboard.press("Space");
    await page.waitForTimeout(600);
    await expect(page.locator("[data-kbc-whichkey]")).toHaveCount(0);
    await expect(page).toHaveURL(new RegExp(`~reviews/${reviewId}$`));
  });

  test("More menu: Space on a focused item never starts a chord, Delete asks and cancel keeps the review", async ({ page }) => {
    await page.goto(room());
    await expect(page.locator("[data-kbc-review-title]")).toBeVisible({ timeout: 15_000 });
    await page.locator("[data-kbc-review-more]").click();
    await expect(page.getByRole("menu")).toBeVisible();
    // The first item is focused on open; ArrowDown moves to Delete.
    await expect(page.locator("[data-kbc-review-toggle-state]")).toBeFocused();
    await page.keyboard.press("ArrowDown");
    await expect(page.locator("[data-kbc-review-delete]")).toBeFocused();
    await page.keyboard.press("Space");
    // The item was activated (the confirm host asks); no chord indicator ever appears.
    await expect(page.locator(".confirm__go")).toBeVisible();
    await page.waitForTimeout(600);
    await expect(page.locator("[data-kbc-whichkey]")).toHaveCount(0);
    await page.locator(".confirm__cancel").click();
    await expect(page.locator(".confirm__go")).toHaveCount(0);
    await expect(page.locator("[data-kbc-review-title]")).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`~reviews/${reviewId}$`));
  });

  test("More menu: Esc closes only the menu", async ({ page }) => {
    await page.goto(room());
    await expect(page.locator("[data-kbc-review-title]")).toBeVisible({ timeout: 15_000 });
    await page.locator("[data-kbc-review-more]").click();
    await expect(page.getByRole("menu")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("menu")).toHaveCount(0);
    await expect(page.locator("[data-kbc-review-more]")).toBeFocused();
    await page.waitForTimeout(600);
    await expect(page.locator("[data-kbc-whichkey]")).toHaveCount(0);
    await expect(page).toHaveURL(new RegExp(`~reviews/${reviewId}$`));
    await expect(page.locator("[data-kbc-review-title]")).toBeVisible();
  });

  test("findings rail: the density toggle names its action", async ({ page }) => {
    await page.goto(room());
    const toggle = page.locator("[data-kbc-review-density-toggle]");
    await expect(toggle).toBeVisible({ timeout: 15_000 });
    await expect(toggle).toHaveAttribute("title", /^Switch to (compact|comfortable) \(Space M\)$/);
    await expect(toggle).toHaveAttribute("aria-pressed", /^(true|false)$/);
    // A plain review has no session: the Intent card is hidden on desktop.
    await expect(page.locator("[data-kbc-review-intent]")).toHaveCount(0);
  });

  test("landing: no all-PRs link, no Open room pill, a chevron on each row", async ({ page }) => {
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews`);
    await expect(page.locator(".kbc-reviews__start")).toBeVisible({ timeout: 15_000 });
    await expect(page.locator("[data-kbc-reviews-all-prs]")).toHaveCount(0);
    await expect(page.locator(".kbc-inbox__open")).toHaveCount(0);
    // Tabs and Start review share one row.
    const tabs = await page.locator("[data-kbc-reviewtabs]").boundingBox();
    const start = await page.locator(".kbc-reviews__start").boundingBox();
    expect(tabs && start).toBeTruthy();
    expect(start!.y).toBeGreaterThanOrEqual(tabs!.y - 1);
    expect(start!.y + start!.height).toBeLessThanOrEqual(tabs!.y + tabs!.height + 1);
    const row = page.locator("[data-kbc-inbox-row]").first();
    // beforeAll created a review, so the inbox has at least one row.
    await expect(row).toBeVisible();
    const go = row.locator("[data-kbc-inbox-go]");
    await expect(go).toHaveCSS("opacity", "0");
    await row.hover();
    await expect(go).toHaveCSS("opacity", "1");
    await expect(row.locator("[role=img]").first()).toHaveAttribute("aria-label", /.+/);
  });
});
