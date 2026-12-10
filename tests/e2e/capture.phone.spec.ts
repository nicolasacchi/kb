import { test, expect } from "@playwright/test";
import { PORT } from "./helpers";

// PHUI2 unit 0b - the phone case of capture.spec.ts, moved out unchanged (same describe titles, same
// assertions) so the phone unit that owns the capture sheet edits a file of its own.

const BASE = `http://127.0.0.1:${PORT}`;

test.describe("capture ergonomics — paste text + chrome entry points (C3)", () => {
  test.describe("mobile (≤860px)", () => {
    test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

    test("Spine capture button opens the sheet; the drawer carries no capture row", async ({
      page,
    }) => {
      await page.goto(`${BASE}/`);
      await page.locator('.kb-head [data-kb-act="capture"]').click();
      await expect(
        page.getByRole("dialog", { name: "capture files" }),
      ).toBeVisible();
      await page.getByRole("button", { name: "close" }).click();
      await expect(
        page.getByRole("dialog", { name: "capture files" }),
      ).toHaveCount(0);

      // C2 retired the NavList drawer capture row — the Spine button
      // above (PH2SHELLA moved it off the tab bar) is mobile's only chrome
      // entry point now (Decision 3; the
      // palette row is the other survivor, exercised via openCaptureSheet
      // in the "quick capture (U6)" describe above).
      await page.locator("[data-kb-spine-menu]").click();
      const drawer = page.locator("[data-kb-sheet]");
      await expect(drawer).toBeVisible();
      await expect(drawer.locator('[data-kb-act="capture"]')).toHaveCount(0);
    });
  });
});
