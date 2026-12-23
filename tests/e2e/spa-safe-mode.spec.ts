import { test, expect } from "@playwright/test";
import { BASE } from "./helpers";

// BPH-A1 (invariant #32): the page is never blank. Two pins:
//  - safe mode (`?safe=1`) renders its strip and Exit leaves it;
//  - when the app bundle never starts, the classic boot guard in index.html shows the
//    static crash card (message, build line, recovery buttons) instead of an empty page,
//    and "Reload in safe mode" gets the app running again.
// The per-region degraded fallbacks (a throwing Header, NotifyHost, tab bar) are pinned by
// vitest (HostBoundary.test.tsx, app.boundaries.test.ts); no production test hook exists to
// make a live region throw.

test.describe("safe mode strip", () => {
  test("?safe=1 shows the strip, drops the param, and Exit leaves safe mode", async ({ page }) => {
    await page.goto(`${BASE}/?safe=1`);
    const strip = page.getByTestId("safe-mode-strip");
    await expect(strip).toBeVisible();
    expect(new URL(page.url()).searchParams.has("safe")).toBe(false);
    expect(await page.evaluate(() => localStorage.getItem("kb:safe"))).toBe("1");

    await strip.getByRole("button", { name: "Exit safe mode" }).click();
    await expect(page.getByTestId("safe-mode-strip")).toHaveCount(0);
    expect(await page.evaluate(() => localStorage.getItem("kb:safe"))).toBeNull();
  });

  test("safe mode survives navigation within the app", async ({ page }) => {
    await page.goto(`${BASE}/?safe=1`);
    await expect(page.getByTestId("safe-mode-strip")).toBeVisible();
    await page.goto(`${BASE}/settings`);
    await expect(page.getByTestId("safe-mode-strip")).toBeVisible();
    await page.evaluate(() => localStorage.removeItem("kb:safe"));
  });
});

test.describe("boot guard crash card", () => {
  test("a bundle that fails to load ends on the card, not a blank page", async ({ page }) => {
    await page.route("**/assets/*.js", (route) => route.abort());
    await page.goto(`${BASE}/`);
    const card = page.locator("#kb-crash");
    await expect(card).toBeVisible();
    await expect(card.getByRole("heading", { name: "kb stopped working" })).toBeVisible();
    await expect(page.locator("#kb-crash-msg")).toContainText("/assets/");
    for (const name of ["Reload", "Reload in safe mode", "Reset local settings", "Copy details"]) {
      await expect(card.getByRole("button", { name, exact: true })).toBeVisible();
    }

    // Let the bundle load again, then take the safe-mode door: the app starts with the strip.
    await page.unroute("**/assets/*.js");
    await card.getByRole("button", { name: "Reload in safe mode" }).click();
    await expect(page.getByTestId("safe-mode-strip")).toBeVisible();
    await expect(page.locator("#kb-crash")).toBeHidden();
    await page.evaluate(() => localStorage.removeItem("kb:safe"));
  });
});
