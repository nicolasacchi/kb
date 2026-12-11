import { expect, type Page } from "@playwright/test";

// DK-TERM-A - the desktop panel's fit seam. The host says `data-kb-term-fit="settled"` when the last of the
// font gate, the debounced resize refit and the fitter's verification passes has run. A box, a wheel gesture
// or a screenshot taken before that line reads a geometry the panel is about to change.

/** Wait until the terminal host has finished fitting: settled, two frames later, settled again. */
export async function awaitFitSettled(page: Page, host = "[data-kb-term]"): Promise<void> {
  await expect(page.locator(host)).toHaveAttribute("data-kb-term-fit", "settled", { timeout: 20_000 });
  // ResizeObserver callbacks run after layout on the next frame, so an initial "settled" can be read before
  // the host's first observer callback marks "pending": cross two frames, then require "settled" again.
  await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
  await expect(page.locator(host)).toHaveAttribute("data-kb-term-fit", "settled", { timeout: 20_000 });
}
