import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { openTermMore } from "./fixtures/term-more";

// SRLABEL — the More menu's "Screen reader mode" row is a real visible, clickable row.

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

test.describe("SRLABEL desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("the Screen reader mode row is visible and a real click toggles it", async ({ page }) => {
    await installFakeTerminal(page, { total: 50, seedLines: 20 });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    // DK-TERM-A: the row is a checkbox row of the More menu; a press closes the menu, so it is reopened each time.
    await openTermMore(page);
    const row = page.locator('[data-testid="kb-term-screen-reader"]');
    await expect(row).toBeVisible();
    const bb = (await row.boundingBox())!;
    expect(bb.height).toBeGreaterThanOrEqual(16);
    expect(bb.width).toBeGreaterThan(100);
    await expect(row).toHaveAttribute("aria-checked", "false");
    await row.click();
    await openTermMore(page);
    await expect(row).toBeChecked();
    expect(await page.evaluate(() => localStorage.getItem("kb-term-screen-reader"))).toBe("1");
    await row.click();
    await openTermMore(page);
    await expect(row).not.toBeChecked();
    expect(await page.evaluate(() => localStorage.getItem("kb-term-screen-reader"))).toBe("0");
  });
});
