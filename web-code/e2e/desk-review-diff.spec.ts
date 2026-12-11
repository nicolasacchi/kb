import { expect, test } from "@playwright/test";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { createReview } from "./phone2-probe";

/// DK-CODEREV-B - the desktop review diff at 1280x720: the toolbar is one row, a section head's Viewed is an Eye
/// over the REAL checkbox, Focus is a named icon link, the composer's modes carry icons (finding mode is two
/// columns), and the drafts tray's padding follows its measured height.

let reviewId: number | null = null;

test.describe("desktop review diff (DK-CODEREV-B)", () => {
  test.use({ reducedMotion: "reduce", viewport: { width: 1280, height: 720 } });
  test.beforeEach(() => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set - global-setup didn't run");
  });
  test.beforeAll(async ({ playwright }) => {
    if (!REPO_DIR) return;
    const request = await playwright.request.newContext();
    reviewId = await createReview(request, "desk review diff");
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    if (reviewId === null) return;
    const request = await playwright.request.newContext();
    await request.delete(`${BASE}/api/reviews/${reviewId}`).catch(() => undefined);
    await request.dispose();
  });

  async function open(page: import("@playwright/test").Page): Promise<void> {
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}/diff`);
    await expect(page.locator("[data-kbc-rdiff-file]").first()).toBeVisible({ timeout: 20_000 });
    await page.evaluate(() => document.fonts.ready);
  }

  test("toolbar: legends hidden, four icon-only controls named, Drafts reads `Drafts 0`", async ({ page }) => {
    await open(page);
    const bar = page.locator("[data-kbc-rdiff-toolbar]");
    const box = await bar.boundingBox();
    // Diagnostics for the next round: where every direct child and cluster sits.
    const rects = await bar.evaluate((el) => {
      const r = (e: Element) => {
        const b = e.getBoundingClientRect();
        return `${Math.round(b.x)},${Math.round(b.y)} ${Math.round(b.width)}x${Math.round(b.height)}`;
      };
      return [
        `toolbar ${r(el)}`,
        ...Array.from(el.children).map((c) => `${c.className || c.tagName} ${r(c)}`),
        ...Array.from(el.querySelectorAll("[data-kb-viewbar-cluster]")).map((c) => `cluster ${r(c)}`),
      ];
    });
    console.log(`DKCODEREVB-TOOLBAR ${rects.join(" | ")}`);
    // One row: the 44 px app-bar row plus its rule. Two rows would be about 90 px.
    expect(box?.height ?? 999, "toolbar is one row").toBeLessThanOrEqual(60);
    for (const legend of ["Patchset", "Navigate", "View", "Unsent"]) {
      const l = bar.locator("legend", { hasText: legend });
      await expect(l).toHaveCount(1);
      const b = await l.boundingBox();
      expect((b?.width ?? 0) <= 2 || (b?.height ?? 0) <= 2, `${legend} legend is not painted`).toBe(true);
    }
    await expect(page.locator("[data-kbc-rdiff-drafts-toggle]")).toHaveText(/Drafts 0/);
    for (const [sel, name] of [
      ["[data-kbc-rdiff-noise]", "Hide noise"],
      ["[data-kbc-rdiff-drafts-toggle]", "Drafts"],
      ["[data-kbc-rdiff-help]", "keyboard shortcuts"],
    ] as const) {
      const el = bar.locator(sel);
      await expect(el.locator("svg").first()).toBeVisible();
      await expect(bar.getByRole("button", { name: new RegExp(name, "i") }).first()).toBeVisible();
    }
  });

  test("section head: Viewed is an Eye over the real checkbox, Focus is a named icon link", async ({ page }) => {
    await open(page);
    const head = page.locator("[data-kbc-rdiff-section]").first();
    const checkbox = head.locator("input[data-kbc-review-viewed]");
    const wrapper = head.locator("label.kbc-rdiff__viewed");
    await expect(wrapper.locator("svg")).toBeVisible();
    await expect(checkbox).toHaveCount(1);
    const progress = page.locator("[data-kbc-review-progress]").first();
    const before = await progress.getAttribute("data-kbc-review-progress");
    await wrapper.click();
    await expect(checkbox).toBeChecked({ timeout: 10_000 });
    await expect(progress).not.toHaveAttribute("data-kbc-review-progress", before ?? "", { timeout: 10_000 });
    await expect(wrapper).toHaveClass(/is-checked/);
    await wrapper.click();
    await expect(checkbox).not.toBeChecked({ timeout: 10_000 });

    const focus = head.getByRole("link", { name: "focus" });
    await expect(focus).toBeVisible();
    await expect(focus.locator("svg")).toBeVisible();
    await focus.click();
    await expect(page).toHaveURL(/\/diff\/.+/);
  });

  test("composer: mode icons, hooks unchanged, finding mode is two columns", async ({ page }) => {
    await open(page);
    await page.locator("[data-kbc-review-compose-new]").first().click();
    const composer = page.locator("[data-kbc-review-composer]").first();
    await expect(composer).toBeVisible();
    for (const mode of ["comment", "finding", "question"]) {
      const btn = composer.locator(`[data-kbc-review-composer-mode-btn="${mode}"]`);
      await expect(btn.locator("svg")).toBeVisible();
      await expect(btn).toHaveText(new RegExp(mode, "i"));
    }
    await composer.locator('[data-kbc-review-composer-mode-btn="finding"]').click();
    const cols = await composer.evaluate((el) => {
      const cs = getComputedStyle(el);
      return { display: cs.display, tracks: cs.gridTemplateColumns.split(" ").length };
    });
    expect(cols).toEqual({ display: "grid", tracks: 2 });
    for (const hook of ["severity", "category", "finding-title", "rationale", "recommendation"]) {
      await expect(composer.locator(`[data-kbc-review-composer-${hook}]`)).toBeVisible();
    }
    await composer.locator("[data-kbc-review-composer-cancel]").first().click();
  });

  test("drafts tray: the diff reserves the tray's measured height", async ({ page }) => {
    await open(page);
    for (let i = 0; i < 2; i++) {
      await page.locator("[data-kbc-review-compose-new]").nth(i).click();
      await page.locator("[data-kbc-review-composer-body]").first().fill(`draft ${i}`);
      await page.locator("[data-kbc-review-composer-submit]").first().click();
      await expect(page.locator("[data-kbc-rdiff-drafts-count]")).toHaveText(String(i + 1), { timeout: 10_000 });
    }
    await expect(page.locator("[data-kbc-rdiff-drafts]")).toBeVisible();
    const m = await page.evaluate(() => {
      const tray = document.querySelector("[data-kbc-rdiff-drafts]")!.getBoundingClientRect();
      const body = document.querySelector(".kbc-rdiff__body")!;
      return {
        tray: tray.height,
        pad: parseFloat(getComputedStyle(body).paddingBottom),
        prop: getComputedStyle(document.querySelector("[data-kbc-rdiff]")!).getPropertyValue("--rdiff-drafts-h").trim(),
        cap: Math.min(window.innerHeight * 0.6, 620),
      };
    });
    expect(m.prop).toMatch(/^\d+px$/);
    expect(m.pad, "padding clears the tray").toBeGreaterThanOrEqual(m.tray);
    // It follows the tray (plus its own offsets), it is not the 60vh maximum.
    expect(m.pad).toBeLessThanOrEqual(m.tray + 64);
    await page.locator("[data-kbc-rdiff-drafts-close]").click();
    await expect(page.locator("[data-kbc-rdiff-drafts]")).toHaveCount(0);
    const after = await page.evaluate(() =>
      getComputedStyle(document.querySelector(".kbc-rdiff__body")!).paddingBottom,
    );
    expect(parseFloat(after)).toBeLessThan(m.pad);
  });
});
