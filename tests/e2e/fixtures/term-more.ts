import { expect, type Page } from "@playwright/test";

// DK-TERM-A - the desktop terminal panel's More menu. The verbs behind the title bar's More button
// (Conversation, Fit, Release, the text size rows, Commands, Find, Full screen, Screen reader mode, the
// readout line, the Icon guide and End) are rows of ONE popover `Menu`. It closes after every row, so a
// spec that wants a second row opens it again.

export const TERM_MORE_BTN = '[data-testid="kb-term-more"]';
export const TERM_MORE_MENU = ".kb-menu__surface";

/** Open the More menu unless it is open already, and wait until it is visible. */
export async function openTermMore(page: Page): Promise<void> {
  if ((await page.locator(TERM_MORE_MENU).count()) === 0) await page.locator(TERM_MORE_BTN).click();
  await expect(page.locator(TERM_MORE_MENU)).toBeVisible();
}

/** Press one row of the More menu (opening it first), by its test id. */
export async function pressTermMoreRow(page: Page, testId: string): Promise<void> {
  await openTermMore(page);
  await page.locator(`${TERM_MORE_MENU} [data-testid="${testId}"]`).click();
}
