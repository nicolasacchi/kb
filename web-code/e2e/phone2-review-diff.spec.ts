import { expect, test, type Page } from "@playwright/test";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { SIZES, createReview, noHorizontalOverflow, type Size } from "./phone2-probe";

// PH2CREVDIFF (PHUI2 CREV-DIFF) - the phone full-page review diff: ONE 44 px toolbar row that never
// scrolls sideways, a one-row file head with a start-truncated path, and 44 px pill / composer / drafts
// targets with 16 px inputs. Every data-kbc-rdiff-* hook keeps its name; the assertions only check where
// the controls now live (the toolbar's More sheet) and how big they are.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const TAP = 43.5; // sub-pixel layout can land at 43.98; a real regression is far below
let reviewId: number | null = null;

test.beforeAll(async ({ playwright }) => {
  if (!REPO_DIR) return;
  const request = await playwright.request.newContext();
  try {
    reviewId = await createReview(request, "phone2 review diff");
  } catch {
    reviewId = null;
  }
  await request.dispose();
});

test.afterAll(async ({ playwright }) => {
  if (reviewId === null) return;
  const request = await playwright.request.newContext();
  await request.delete(`${BASE}/api/reviews/${reviewId}`).catch(() => undefined);
  await request.dispose();
});

async function coarse(page: Page): Promise<void> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setEmulatedMedia", {
    features: [
      { name: "pointer", value: "coarse" },
      { name: "any-pointer", value: "coarse" },
    ],
  });
}

async function openDiff(page: Page, size: Size): Promise<void> {
  test.skip(reviewId === null, "no review could be created");
  await page.setViewportSize(size);
  await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}/diff`);
  await expect(page.locator("[data-kbc-rdiff]")).toBeVisible({ timeout: 15_000 });
  await expect(page.locator("[data-kbc-rdiff-file]").first()).toBeVisible({ timeout: 15_000 });
}

async function box(page: Page, sel: string) {
  const loc = page.locator(sel).first();
  await expect(loc, sel).toBeVisible();
  const b = await loc.boundingBox();
  expect(b, sel).not.toBeNull();
  return b!;
}

const openMore = async (page: Page) => {
  await page.locator("[data-kbc-rdiff-more]").click();
  await expect(page.getByRole("dialog", { name: "Review diff options" })).toBeVisible();
};

for (const size of SIZES) {
  const sz = `${size.width}x${size.height}`;

  test.describe(`review diff phone ${sz}`, () => {
    test("toolbar is one row that never scrolls sideways; no Layout, no jump input", async ({ page }) => {
      await openDiff(page, size);
      const tb = page.locator("[data-kbc-rdiff-toolbar]");
      const m = await tb.evaluate((el) => ({ sw: el.scrollWidth, cw: el.clientWidth, h: el.getBoundingClientRect().height }));
      expect(m.h, `${sz} toolbar height`).toBeLessThanOrEqual(48);
      expect(m.sw, `${sz} toolbar scrollWidth`).toBeLessThanOrEqual(m.cw);
      await expect(page.locator("[data-kbc-rdiff-jump]")).toHaveCount(0);
      await expect(page.locator("[data-kbc-diff-mode-toggle]")).toHaveCount(0);
      await expect(page.locator(".kbc-rdiff__help")).toHaveCount(0);
      expect(await noHorizontalOverflow(page), `${sz} page overflow`).toBeLessThanOrEqual(0);
      const title = await box(page, "[data-kbc-rdiff-title]");
      expect(title.width, `${sz} title keeps room`).toBeGreaterThanOrEqual(48);
      for (const sel of [
        "[data-kbc-rdiff-back]",
        "[data-kbc-rdiff-files-toggle]",
        "[data-kbc-rdiff-next-file]",
        "[data-kbc-rdiff-more]",
      ]) {
        const b = await box(page, sel);
        expect(b.height, `${sz} ${sel} h`).toBeGreaterThanOrEqual(TAP);
        expect(b.width, `${sz} ${sel} w`).toBeGreaterThanOrEqual(TAP);
      }
      // Prev is disabled on the first file but still a 44 px cell.
      const prev = await page.locator("[data-kbc-rdiff-prev-file]").boundingBox();
      expect(prev!.height).toBeGreaterThanOrEqual(TAP);
    });

    test("the files toggle keeps its name and opens the file drawer", async ({ page }) => {
      await openDiff(page, size);
      const toggle = page.locator("[data-kbc-rdiff-files-toggle]");
      await expect(toggle).toHaveAttribute("aria-label", "jump to file");
      await expect(toggle).toContainText(/\d+\/\d+/);
      await toggle.click();
      await expect(page.locator("[data-kbc-drawer]")).toBeVisible();
    });

    test("More holds Patchset, Context, Changed|All, Hide noise, Lanes, Drafts, Tour and Help, and each acts", async ({ page }) => {
      await openDiff(page, size);
      await openMore(page);
      const sheet = page.getByRole("dialog", { name: "Review diff options" });
      await expect(sheet.locator("[data-kbc-rdiff-ps]")).toBeVisible();
      await expect(sheet.locator("[data-kbc-rdiff-psw]")).toBeVisible();
      await expect(sheet.locator('[data-kbc-rdiff-files-mode="changed"]')).toBeVisible();
      await expect(sheet.locator('[data-kbc-rdiff-files-mode="all"]')).toBeVisible();
      await expect(sheet.locator("[data-kbc-rdiff-tour-start]")).toBeVisible();
      await expect(sheet.locator("[data-kbc-rdiff-help]")).toBeVisible();

      // Context: a select at 16 px that writes ?ctx=.
      const ctx = sheet.locator("[data-kbc-rdiff-ctx]");
      expect(await ctx.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(16);
      expect((await ctx.boundingBox())!.height).toBeGreaterThanOrEqual(TAP);
      await ctx.selectOption("10");
      await expect(page).toHaveURL(/ctx=10/);

      // Hide noise: the row is a toggle that flips its hook value and keeps the sheet open.
      const noise = sheet.locator("[data-kbc-rdiff-noise]");
      await expect(noise).toHaveAttribute("data-kbc-rdiff-noise", "shown");
      await noise.click();
      await expect(sheet.locator("[data-kbc-rdiff-noise]")).toHaveAttribute("data-kbc-rdiff-noise", "collapsed");

      // Lanes: a select that writes ?overlay=.
      await sheet.locator("[data-kbc-rdiff-overlay-select]").selectOption("findings");
      await expect(page).toHaveURL(/overlay=findings/);

      // Drafts toggles the tray and closes the sheet.
      await sheet.locator("[data-kbc-rdiff-drafts-toggle]").click();
      await expect(page.locator("[data-kbc-rdiff-drafts]")).toBeVisible();
      await page.locator("[data-kbc-rdiff-drafts-close]").click();
      await expect(page.locator("[data-kbc-rdiff-drafts]")).toHaveCount(0);

      // Tour: starting it turns the row into Exit.
      await openMore(page);
      await page.locator("[data-kbc-rdiff-tour-start]").click();
      await openMore(page);
      await expect(page.locator("[data-kbc-rdiff-tour-exit]")).toBeVisible();
      await page.locator("[data-kbc-rdiff-tour-exit]").click();

      // Help opens the keyboard sheet.
      await openMore(page);
      await page.locator("[data-kbc-rdiff-help]").click();
      await expect(page.getByRole("dialog", { name: "keyboard shortcuts" })).toBeVisible();
    });

    test("file head is one row with the path tail visible; collapse, viewed and More are 44 px cells", async ({ page }) => {
      await openDiff(page, size);
      const head = page.locator("[data-kbc-rdiff-section]").first();
      const hb = await head.boundingBox();
      expect(hb!.height, `${sz} head height`).toBeLessThanOrEqual(48);
      const path = await box(page, ".kbc-rdiff__section-path--phone");
      expect(path.width, `${sz} path width`).toBeGreaterThanOrEqual(120);
      for (const sel of [
        "[data-kbc-rdiff-collapse]",
        "[data-kbc-review-viewed]",
        "[data-kbc-rdiff-section-more]",
      ]) {
        const loc = page.locator(sel).first();
        // The checkbox sits inside a label cell; measure the cell.
        const target = sel === "[data-kbc-review-viewed]" ? loc.locator("xpath=..") : loc;
        const b = await target.boundingBox();
        expect(b, sel).not.toBeNull();
        expect(b!.height, `${sz} ${sel} h`).toBeGreaterThanOrEqual(TAP);
        expect(b!.width, `${sz} ${sel} w`).toBeGreaterThanOrEqual(TAP);
      }
      // Start truncation: the box clips at the START (rtl), so the file name is what stays.
      const dir = await page.locator(".kbc-rdiff__section-path--phone").first().evaluate((el) => getComputedStyle(el).direction);
      expect(dir).toBe("rtl");
      await expect(page.locator(".kbc-rdiff__section-path--phone").first()).toContainText("feature_x.rs");
      await expect(page.locator("[data-kbc-rdiff-focus]")).toHaveCount(0);
      await expect(page.locator("[data-kbc-rdiff-file-legend-btn]")).toHaveCount(0);
    });

    test("file head More holds Focus and the legend", async ({ page }) => {
      await openDiff(page, size);
      await page.locator("[data-kbc-rdiff-section-more]").first().click();
      const sheet = page.getByRole("dialog", { name: "File actions" });
      await expect(sheet.locator("[data-kbc-rdiff-focus]")).toBeVisible();
      await expect(sheet.locator("[data-kbc-rdiff-file-legend]")).toBeVisible();
      await sheet.locator("[data-kbc-rdiff-focus]").click();
      await expect(page).toHaveURL(/\/diff\/.+feature_x\.rs/);
    });

    test("the sticky head pins under the toolbar", async ({ page }) => {
      await openDiff(page, size);
      const m = await page.evaluate(() => {
        const tb = document.querySelector("[data-kbc-rdiff-toolbar]")!.getBoundingClientRect();
        const hd = document.querySelector("[data-kbc-rdiff-section]")!.getBoundingClientRect();
        return { tbBottom: tb.bottom, hdTop: hd.top };
      });
      expect(m.hdTop + 1, `${sz} head top vs toolbar bottom`).toBeGreaterThanOrEqual(m.tbBottom);
    });

    test("tapping a line shows a 44 px New/Old pill that opens the composer with 16 px inputs and 44 px actions", async ({ page }) => {
      await coarse(page);
      await openDiff(page, size);
      const line = page.locator(`[data-kbc-rdiff-file="feature_x.rs"] .kbc-diff__line`).first();
      await expect(line).toBeVisible();
      await line.click();
      const pill = page.locator("[data-kbc-diff-pill]");
      await expect(pill).toBeVisible();
      for (const side of ["new", "old"]) {
        const b = pill.locator(`[data-kbc-diff-pill-side="${side}"]`);
        if ((await b.count()) === 0) continue; // an added line has no old side
        const bb = await b.boundingBox();
        expect(bb!.height).toBeGreaterThanOrEqual(TAP);
        expect(bb!.width).toBeGreaterThanOrEqual(TAP);
      }
      // The pill never leaves the viewport (the first line is the clip case).
      const pb = (await pill.boundingBox())!;
      expect(pb.y).toBeGreaterThanOrEqual(0);
      expect(pb.x + pb.width).toBeLessThanOrEqual(size.width + 1);
      await pill.locator('[data-kbc-diff-pill-side="new"]').click();
      await expect(page.locator("[data-kbc-review-composer]")).toBeVisible();
      const body = page.locator("[data-kbc-review-composer-body]");
      expect(await body.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(16);
      const intent = page.locator("[data-kbc-review-composer-intent]");
      expect(await intent.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(16);
      for (const sel of ["[data-kbc-review-composer-submit]", "[data-kbc-review-composer-cancel]", '[data-kbc-review-composer-mode-btn="question"]']) {
        const b = await box(page, sel);
        expect(b.height, `${sz} ${sel}`).toBeGreaterThanOrEqual(TAP);
      }
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
    });

    test("a refused review write keeps its caption and disables the finding submit on a phone", async ({ page }) => {
      await page.route("**/api/identity", async (route) => {
        const upstream = await route.fetch();
        const body = (await upstream.json()) as Record<string, unknown>;
        await route.fulfill({ response: upstream, json: { ...body, review_mutations_admitted: false } });
      });
      await coarse(page);
      await openDiff(page, size);
      await page.locator(`[data-kbc-rdiff-file="feature_x.rs"] .kbc-diff__line`).first().click();
      await page.locator('[data-kbc-diff-pill-side="new"]').click();
      const finding = page.locator('[data-kbc-review-composer-mode-btn="finding"]');
      if ((await finding.count()) === 0) test.skip(true, "finding mode is not offered on this build");
      await finding.click();
      await expect(page.locator("[data-kbc-review-composer-finding-admit-hint]")).toBeVisible();
      await expect(page.locator("[data-kbc-review-composer-submit-finding]")).toBeDisabled();
    });

    test("a draft lands in the tray, whose buttons are 44 px", async ({ page }) => {
      await coarse(page);
      await openDiff(page, size);
      await page.locator(`[data-kbc-rdiff-file="feature_x.rs"] .kbc-diff__line`).first().click();
      await page.locator('[data-kbc-diff-pill-side="new"]').click();
      await page.locator("[data-kbc-review-composer-body]").fill("phone draft");
      await page.locator("[data-kbc-review-composer-submit]").click();
      await openMore(page);
      await page.locator("[data-kbc-rdiff-drafts-toggle]").click();
      const tray = page.locator("[data-kbc-rdiff-drafts]");
      await expect(tray).toBeVisible();
      await expect(page.locator("[data-kbc-rdiff-draft]")).toHaveCount(1);
      for (const sel of ["[data-kbc-rdiff-drafts-close]", "[data-kbc-rdiff-drafts-publish]"]) {
        const b = await box(page, sel);
        expect(b.height, `${sz} ${sel}`).toBeGreaterThanOrEqual(TAP);
      }
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
    });
  });
}

test("the More sheet closes on Escape", async ({ page }) => {
  test.skip(reviewId === null, "no review could be created");
  await openDiff(page, SIZES[1]);
  await openMore(page);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "Review diff options" })).toBeHidden();
});
