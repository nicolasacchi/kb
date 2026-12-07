import { expect, type Page } from "@playwright/test";

// PHUI-TERM - the phone More sheet. The verbs that used to be title-bar text buttons and a dock head row
// (Fit to phone, Release grid, the font stepper, Commands, Edit quick replies, Full screen, the Icon guide,
// End) are rows of ONE bottom panel opened by the title bar's More button.

export const MORE_BTN = '[data-testid="kb-term-phone-more"]';
export const MORE_SHEET = '[data-testid="kb-term-more-sheet"]';
export const MORE_ROW = {
  fit: '[data-testid="kb-term-more-fit"]',
  release: '[data-testid="kb-term-more-release"]',
  fontDown: '[data-testid="kb-term-phone-font-down"]',
  fontUp: '[data-testid="kb-term-phone-font-up"]',
  fontSize: '[data-testid="kb-term-phone-font-size"]',
  replies: '[data-testid="kb-term-more-replies"]',
  commands: '[data-testid="kb-term-more-commands"]',
  fullscreen: '[data-testid="kb-term-phone-fullscreen"]',
  guide: '[data-testid="kb-term-more-guide"]',
  end: '[data-testid="kb-term-end"]',
} as const;

/** Open the More sheet with a tap on its button, unless it is open already. */
export async function openMore(page: Page): Promise<void> {
  if ((await page.locator(MORE_SHEET).count()) === 0) await page.locator(MORE_BTN).click();
  await expect(page.locator(MORE_SHEET)).toBeVisible();
}

/** Tap one row of the More sheet (opening it first). The sheet closes after every row but the font stepper. */
export async function tapMoreRow(page: Page, row: keyof typeof MORE_ROW): Promise<void> {
  await openMore(page);
  await page.locator(MORE_ROW[row]).click();
}

export const MORE_SCRIM = '[data-testid="kb-term-more-scrim"]';

/** Close the More sheet with a tap on its scrim (the corner above the panel), unless it is closed already. */
export async function closeMore(page: Page): Promise<void> {
  if ((await page.locator(MORE_SHEET).count()) === 0) return;
  await page.locator(MORE_SCRIM).click({ position: { x: 6, y: 6 } });
  await expect(page.locator(MORE_SHEET)).toHaveCount(0);
}
