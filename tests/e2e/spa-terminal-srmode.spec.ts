import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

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
    await page.locator('[data-testid="kb-term-more"] > summary').click();
    const label = page.locator('[data-testid="kb-term-screen-reader-label"]');
    const box = page.locator('[data-testid="kb-term-screen-reader"]');
    await expect(label).toBeVisible();
    const bb = (await label.boundingBox())!;
    expect(bb.height).toBeGreaterThanOrEqual(16);
    expect(bb.width).toBeGreaterThan(100);
    await label.click();
    await expect(box).toBeChecked();
    expect(await page.evaluate(() => localStorage.getItem("kb-term-screen-reader"))).toBe("1");
    await label.click();
    await expect(box).not.toBeChecked();
    expect(await page.evaluate(() => localStorage.getItem("kb-term-screen-reader"))).toBe("0");
  });
});
