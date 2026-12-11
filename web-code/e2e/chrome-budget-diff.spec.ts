import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { createReview } from "./phone2-probe";

/// DK-CODEREV-B - the chrome budget of the full-page review diff at both desktop sizes: how many pixels of
/// fixed/sticky page chrome sit on the top edge. ui/chrome-budget.json (`kb-code.reviewDiff`) holds the frozen
/// numbers; the diff unit lowers them in the PR that removes chrome. The helper is a copy of the one in
/// chrome-budget.spec.ts (that spec is not edited).
const budgets = JSON.parse(
  readFileSync(resolve(__dirname, "..", "..", "ui", "chrome-budget.json"), "utf8"),
) as { "kb-code": { reviewDiff: { "1280": number; "1920": number } } };

async function pinnedTopChrome(page: Page): Promise<number> {
  return page.evaluate(() => {
    const vh = window.innerHeight;
    const spans: Array<[number, number]> = [];
    for (const el of Array.from(document.querySelectorAll<HTMLElement>("body *"))) {
      const cs = getComputedStyle(el);
      if (cs.position !== "fixed" && cs.position !== "sticky") continue;
      if (cs.display === "none" || cs.visibility === "hidden") continue;
      const r = el.getBoundingClientRect();
      if (r.width < 1 || r.height < 1) continue;
      if (r.top > 0.5 || r.bottom <= 0) continue;
      if (r.height > vh / 2) continue;
      spans.push([Math.max(0, r.top), r.bottom]);
    }
    spans.sort((a, b) => a[0] - b[0]);
    let total = 0;
    let end = -Infinity;
    let start = 0;
    for (const [s, e] of spans) {
      if (s > end) {
        if (end > -Infinity) total += end - start;
        start = s;
        end = e;
      } else if (e > end) end = e;
    }
    if (end > -Infinity) total += end - start;
    return Math.round(total);
  });
}

function assertBudget(app: string, route: string, measured: number, budget: number): void {
  console.log(`chrome-budget: ${app}.${route} measured=${measured} budget=${budget}`);
  expect(measured, `${app}.${route} chrome grew past ui/chrome-budget.json`).toBeLessThanOrEqual(budget);
  expect(measured, `${app}.${route} is under budget by >4px: lower ui/chrome-budget.json`).toBeGreaterThanOrEqual(
    budget - 4,
  );
}

let reviewId: number | null = null;

test.describe("kb-code review diff top chrome (DK-CODEREV-B)", () => {
  test.use({ reducedMotion: "reduce" });
  // beforeEach, not describe-level: REPO_DIR is only set once global-setup has run.
  test.beforeEach(() => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set — global-setup didn't run");
  });

  test.beforeAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    reviewId = await createReview(request, "chrome budget diff");
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    if (reviewId === null) return;
    const request = await playwright.request.newContext();
    await request.delete(`${BASE}/api/reviews/${reviewId}`).catch(() => undefined);
    await request.dispose();
  });

  for (const [w, h] of [
    [1280, 720],
    [1920, 1080],
  ] as const) {
    test(`review diff at ${w}x${h} stays within ui/chrome-budget.json`, async ({ page }) => {
      await page.setViewportSize({ width: w, height: h });
      await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}/diff`);
      await expect(page.locator("[data-kbc-rdiff-file]").first()).toBeVisible({ timeout: 15_000 });
      await page.evaluate(() => document.fonts.ready);
      assertBudget("kb-code", `reviewDiff.${w}`, await pinnedTopChrome(page), budgets["kb-code"].reviewDiff[String(w) as "1280" | "1920"]);
    });
  }
});
