import { test, expect, type Page } from "@playwright/test";
import { BASE, installCloseWatcherStub } from "./helpers";

// PHUI2 unit 0b: the 390x844 cases moved to spa-close-request.phone.spec.ts; the desktop parity block stays here.
//
// AH4 — mobile sheets and drawers answer the platform close request
// (Android Back / swipe-back) through `useCloseRequest`, with no history
// entry. Real Back cannot be driven here, so a CloseWatcher stub with the
// platform's semantics stands in (helpers.ts); `__cw.live` counts watchers
// that have not been destroyed.

const ARTIFACT = "/a/canon/kitchen-sink.html";
const cw = (page: Page) =>
  page.evaluate(() => {
    const c = (window as unknown as { __cw: { made: number; live: number } }).__cw;
    return { made: c.made, live: c.live };
  });

test.describe("close request: desktop parity (1280x720)", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("the docked rail never creates a watcher", async ({ page }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}${ARTIFACT}`);
    await page.locator('[data-kb-act="dock-versions"]').click();
    expect((await cw(page)).made).toBe(0);
  });

  // A marker tap inside the artifact sets `inspectorOpen` on desktop too
  // (onFocusComment). The `isMobile &&` gate is what keeps it from creating a
  // watcher and blurring the focused artifact iframe.
  // invariant:30
  test("a comment-marker tap inside the artifact creates no watcher and keeps iframe focus", async ({
    page,
  }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}${ARTIFACT}`);
    const frame = page.frameLocator(".detail__frame");
    await frame.locator("h1").first().click();
    expect(await page.evaluate(() => document.activeElement?.tagName)).toBe("IFRAME");

    await frame.locator(":root").evaluate(() => {
      window.parent.postMessage({ type: "cm:focus", commentId: "ah4-probe" }, "*");
    });
    // onFocusComment ran: it opens the comments panel in the docked rail.
    await expect(page.getByRole("complementary", { name: "comments" })).toBeVisible();
    await page.waitForTimeout(250);
    expect((await cw(page)).made).toBe(0);
    expect(await page.evaluate(() => document.activeElement?.tagName)).toBe("IFRAME");
  });
});
