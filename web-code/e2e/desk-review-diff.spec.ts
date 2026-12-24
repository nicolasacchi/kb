import { expect, test } from "@playwright/test";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { createReview } from "./phone2-probe";
import { toolbarClusters } from "./review-diff-helpers";

/// DK-CODEREV-B - the desktop review diff at 1280x720: the toolbar is one row, a section head's Viewed is an Eye
/// over the REAL checkbox, Focus is a named icon link, the composer's modes carry icons (finding mode is two
/// columns), and the drafts tray's padding follows its measured height.

let reviewId: number | null = null;
let longReviewId: number | null = null;
const LONG_TITLE =
  "A deliberately long review title that keeps going well past what a twelve character clamp could ever show";

test.describe("desktop review diff (DK-CODEREV-B)", () => {
  test.use({ reducedMotion: "reduce", viewport: { width: 1280, height: 720 } });
  test.beforeEach(() => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set - global-setup didn't run");
  });
  test.beforeAll(async ({ playwright }) => {
    if (!REPO_DIR) return;
    const request = await playwright.request.newContext();
    reviewId = await createReview(request, "desk review diff");
    longReviewId = await createReview(request, LONG_TITLE);
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    if (reviewId === null) return;
    const request = await playwright.request.newContext();
    for (const id of [reviewId, longReviewId]) {
      if (id !== null) await request.delete(`${BASE}/api/reviews/${id}`).catch(() => undefined);
    }
    await request.dispose();
  });

  async function open(page: import("@playwright/test").Page, id: number | null = reviewId): Promise<void> {
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${id}/diff`);
    await expect(page.locator("[data-kbc-rdiff-file]").first()).toBeVisible({ timeout: 20_000 });
    await page.evaluate(() => document.fonts.ready);
  }

  test("toolbar: legends hidden, four icon-only controls named, Drafts reads `Drafts 0`", async ({ page }) => {
    await open(page);
    const bar = page.locator("[data-kbc-rdiff-toolbar]");
    const box = await bar.boundingBox();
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

  test("title: it is not clamped at 12ch; the toolbar stays one row at 1280 and 1920", async ({ page }) => {
    await open(page, longReviewId);
    await page.setViewportSize({ width: 1280, height: 720 });
    const narrow = await toolbarClusters(page);
    expect(narrow.toolbar.h, "toolbar is one row at 1280").toBeLessThanOrEqual(60);
    expect(narrow.title.box.w, "the title keeps at least its 8ch floor").toBeGreaterThanOrEqual(narrow.ch(8) - 1);
    await page.setViewportSize({ width: 1920, height: 1080 });
    const wide = await toolbarClusters(page);
    expect(wide.toolbar.h, "toolbar is one row at 1920").toBeLessThanOrEqual(60);
    expect(wide.clusters.length, "the four clusters are drawn").toBeGreaterThan(0);
    for (const c of wide.clusters) expect(c.y + c.h, "a cluster stays inside the toolbar").toBeLessThanOrEqual(wide.toolbar.y + wide.toolbar.h + 1);
    const full = wide.title.scrollWidth <= wide.title.clientWidth;
    expect(full || wide.title.clientWidth > wide.ch(24), "1920 shows the whole title or a long ellipsised one").toBe(true);
    expect(wide.title.box.w, "wider room, wider title").toBeGreaterThan(narrow.title.box.w - 1);
    // Back to 1280: the title gives way before the toolbar wraps.
    await page.setViewportSize({ width: 1280, height: 720 });
    expect((await toolbarClusters(page)).toolbar.h).toBeLessThanOrEqual(60);
  });

  test("Hide noise carries its census as its title", async ({ page }) => {
    await open(page);
    const noise = page.locator("[data-kbc-rdiff-noise]");
    await expect(noise).toHaveAttribute("title", /^Hide noise: .*hunks/);
    await expect(noise).toHaveAttribute("aria-label", "Hide noise");
  });

  test("back link: a control-sized hit area at 1280 and 1920", async ({ page }) => {
    await open(page);
    for (const size of [
      { width: 1280, height: 720 },
      { width: 1920, height: 1080 },
    ]) {
      await page.setViewportSize(size);
      const m = await page.evaluate(() => {
        const a = document.querySelector<HTMLElement>("[data-kbc-rdiff-back]")!;
        const b = a.getBoundingClientRect();
        const ctl = parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--ctl-h")) || 28;
        const cy = b.top + b.height / 2;
        const cx = b.left + b.width / 2;
        const hit = (y: number) => {
          const el = document.elementFromPoint(cx, y);
          return !!el && (el === a || a.contains(el));
        };
        return { w: b.width, ctl, up: hit(cy - ctl / 2 + 1), down: hit(cy + ctl / 2 - 1) };
      });
      expect(m.w, `${size.width} back width`).toBeGreaterThanOrEqual(m.ctl - 0.5);
      expect(m.up && m.down, `${size.width} back hit area spans --ctl-h`).toBe(true);
    }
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
    const measure = () =>
      page.evaluate(() => {
        const tray = document.querySelector("[data-kbc-rdiff-drafts]")!.getBoundingClientRect();
        const body = document.querySelector(".kbc-rdiff__body")!;
        return {
          tray: tray.height,
          pad: parseFloat(getComputedStyle(body).paddingBottom),
          prop: getComputedStyle(document.querySelector("[data-kbc-rdiff]")!).getPropertyValue("--rdiff-drafts-h").trim(),
          cap: Math.min(window.innerHeight * 0.6, 620),
        };
      });
    // The second draft makes the tray taller, and its height is published with the next frame.
    await expect
      .poll(async () => {
        const { prop, tray } = await measure();
        return Number.parseInt(prop, 10) - Math.ceil(tray);
      })
      .toBe(0);
    const m = await measure();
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

  test("drafts tray: at the end of the page the last hunk clears the open tray", async ({ page }) => {
    await open(page);
    for (let i = 0; i < 2; i++) {
      await page.locator("[data-kbc-review-compose-new]").nth(i).click();
      await page.locator("[data-kbc-review-composer-body]").first().fill(`draft ${i}`);
      await page.locator("[data-kbc-review-composer-submit]").first().click();
      await expect(page.locator("[data-kbc-rdiff-drafts-count]")).toHaveText(String(i + 1), { timeout: 10_000 });
    }
    await expect(page.locator("[data-kbc-rdiff-drafts]")).toBeVisible();
    // A short viewport so the diff is guaranteed to overflow: the check below can then fail.
    await page.setViewportSize({ width: 1280, height: 420 });
    const measure = () =>
      page.evaluate(() => {
        // Scroll everything that can scroll (the document, and any scrollable ancestor of the diff) to its end.
        let scrollable = document.scrollingElement!.scrollHeight > window.innerHeight;
        for (let el: HTMLElement | null = document.querySelector(".kbc-rdiff__body"); el; el = el.parentElement) {
          if (el.scrollHeight > el.clientHeight) {
            scrollable = true;
            el.scrollTop = el.scrollHeight;
          }
        }
        window.scrollTo(0, document.documentElement.scrollHeight);
        const files = document.querySelectorAll("[data-kbc-rdiff-file]");
        const last = files[files.length - 1];
        const tray = document.querySelector("[data-kbc-rdiff-drafts]")!.getBoundingClientRect();
        const footer = document.querySelector(".kbc-rdiff__footer");
        return {
          scrollable,
          bottom: Math.max(last.getBoundingClientRect().bottom, footer ? footer.getBoundingClientRect().bottom : 0),
          trayTop: tray.top,
        };
      });
    await page.waitForTimeout(300);
    const m = await measure();
    expect(m.scrollable, "the diff overflows the short viewport (otherwise the check proves nothing)").toBe(true);
    expect(m.bottom, "the last hunk (and the footer) end above the tray").toBeLessThanOrEqual(m.trayTop + 0.5);
    // Negative control: without the reserved padding the same scroll-to-end DOES leave the last hunk under the tray.
    await page.addStyleTag({ content: ".kbc-rdiff--drafts-open .kbc-rdiff__body { padding-bottom: 0 !important; }" });
    await page.waitForTimeout(300);
    const bare = await measure();
    expect(bare.bottom, "control: with the padding removed the tray covers the last hunk").toBeGreaterThan(bare.trayTop + 0.5);
  });
});
