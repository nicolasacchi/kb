import { expect, test } from "@playwright/test";
import { BASE } from "./helpers";
import { expectTapHeight } from "./phone2-probe";

/// v0.44 X2 (A9.f7) - V80-R7's touch-target floor, asserted in a browser. PHUI2 unit 0b split this
/// file per surface (a pure move: same describe title, same test titles, same assertions). R7 swept six
/// pages (Home, Search, Reader, Reviews, Room, review-diff) with `min-height: 44px` / padding +
/// negative-margin hit-slop under `@media (pointer: coarse)`; `hasTouch` + `isMobile` make the pointer
/// coarse, so the real media query applies.

test.describe("V80-R7 touch targets are >= 44px on the six named pages (A9.f7)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("coarse pointer is in effect", async ({ page }) => {
    await page.goto(`${BASE}/`);
    expect(await page.evaluate(() => window.matchMedia("(pointer: coarse)").matches)).toBe(true);
  });

  test("Home", async ({ page }) => {
    await page.goto(`${BASE}/`);
    await expectTapHeight(page, ".kbc-home-card__name");
  });
});
