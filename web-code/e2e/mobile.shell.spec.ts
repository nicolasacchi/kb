import { expect, test } from "@playwright/test";
import { KNOWN_FILE, KNOWN_SYMBOL } from "./fixture-repo";
import { BASE, REPO_NAME } from "./helpers";
import { cwLive, cwMade, cwRequestClose, installCloseWatcherStub } from "./phone2-probe";

/// PHUI2 unit 0b - split out of mobile.spec.ts (a pure move: same titles, same assertions) so the phone
/// units that own the shell (nav sheet, action menu) edit a file of their own. The original header follows.
///
/// F5 ("kb-code v2 — The Operable Reader", mobile shell) end to end: the
/// hamburger-driven tree drawer, the inspector's mobile bottom sheet, splits
/// stacking vertically at a phone's width, and — the invariant this whole
/// suite exists to police — that NONE of it leaks into the desktop DOM. Runs
/// against the SAME fixture repo every other e2e spec shares.
///
/// Mobile specs pin the viewport to 390×844 (a common phone size); the
/// desktop-parity spec pins 1280×720 explicitly rather than relying on the
/// config's own "Desktop Chrome" default, so this file's intent reads
/// correctly even if that default ever changes.

const MOBILE_VIEWPORT = { width: 390, height: 844 };

test.describe("Close request (AH4)", () => {
  test.use({ viewport: MOBILE_VIEWPORT });

  test("nav sheet and its theme picker close one layer per request", async ({ page }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });
    await page.locator("[data-kb-spine-menu]").click();
    await expect(page.locator("[data-kbc-navsheet]")).toBeVisible();
    expect(await cwLive(page)).toBe(1);

    await page.locator("[data-kbc-nav-theme-picker]").click();
    await expect(page.locator(".kbc-themepicker--sheet")).toBeVisible();
    expect(await cwLive(page)).toBe(2);

    await cwRequestClose(page);
    await expect(page.locator(".kbc-themepicker--sheet")).toHaveCount(0);
    await expect(page.locator("[data-kbc-navsheet]")).toBeVisible();
    expect(await cwLive(page)).toBe(1);

    await cwRequestClose(page);
    await expect(page.locator("[data-kbc-navsheet]")).toHaveCount(0);
  });

  test("the action menu sheet closes on the platform request", async ({ page }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });
    expect(await cwMade(page)).toBe(0);
    // The pointer door (a context menu inside the buffer) opens the ONE menu,
    // which is the bottom sheet at this width.
    await page
      .locator(".kbc-codeview .cm-content")
      .getByText(KNOWN_SYMBOL)
      .first()
      .click({ button: "right" });
    const menu = page.locator("[data-kbc-action-menu]");
    await expect(menu).toHaveClass(/kbc-actions--sheet/, { timeout: 15_000 });
    expect(await cwLive(page)).toBe(1);
    await cwRequestClose(page);
    await expect(menu).toHaveCount(0);
    expect(await cwLive(page)).toBe(0);
  });
});
