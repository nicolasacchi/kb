import { expect, test } from "@playwright/test";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { expectTapHeight } from "./phone2-probe";

/// v0.44 X2 (A9.f7) - V80-R7's touch-target floor, asserted in a browser. PHUI2 unit 0b split this
/// file per surface (a pure move: same describe title, same test titles, same assertions). R7 swept six
/// pages (Home, Search, Reader, Reviews, Room, review-diff) with `min-height: 44px` / padding +
/// negative-margin hit-slop under `@media (pointer: coarse)`; `hasTouch` + `isMobile` make the pointer
/// coarse, so the real media query applies.

test.describe("V80-R7 touch targets are >= 44px on the six named pages (A9.f7)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("Reviews list", async ({ page }) => {
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews`);
    await expectTapHeight(page, ".kbc-reviews__start");
  });

  test("Room and review-diff", async ({ page, request }) => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set - global-setup didn't run");
    const createRes = await request.post(`${BASE}/api/reviews`, {
      data: { repo: REPO_NAME, head_ref: "feature-x", base_ref: "main", title: "e2e touch targets" },
    });
    expect(createRes.ok(), `create review: ${createRes.status()} ${await createRes.text()}`).toBeTruthy();
    const { id } = (await createRes.json()) as { id: number };

    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${id}`);
    await expectTapHeight(page, ".kbc-review__back");

    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${id}/diff`);
    await expectTapHeight(page, ".kbc-rdiff__back");
  });
});
