import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// PHUIPOL2 - the launch sheet with the soft keyboard up. The keyboard is modelled the way the phone layout
// probe models it (CDP shrinks the layout and the visual viewport to 480 px, the screen keeps its size; real
// Android keyboards are only approximated). At 390x844 shrunk to 480, the focused field of each step (the
// directory on the new-session form, the first prompt on the confirm step) must lie inside the visual viewport
// and be the topmost element at its centre: the sticky footer must not cover it.
// CHROMIUM only; this spec name does not match PHONE_SPEC, so it runs on default chromium.

const W = 390;
const SCREEN_H = 844;
const KB_H = 480;

async function shrink(page: Page, height: number): Promise<void> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setDeviceMetricsOverride", {
    width: W,
    height,
    deviceScaleFactor: 1,
    mobile: true,
    screenWidth: W,
    screenHeight: SCREEN_H,
  });
  await expect.poll(() => page.evaluate(() => Math.round(window.visualViewport?.height ?? 0))).toBe(height);
  await page.waitForTimeout(500);
}

/** The field is inside the visual viewport and nothing else (the footer) is on top at its centre. */
async function visibleAndUncovered(page: Page, testid: string): Promise<void> {
  const r = await page.evaluate((id) => {
    const el = document.querySelector<HTMLElement>(`[data-testid="${id}"]`);
    if (!el) return null;
    const b = el.getBoundingClientRect();
    const vv = window.visualViewport!;
    const top = document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2);
    return {
      top: b.top - vv.offsetTop,
      bottom: b.bottom - vv.offsetTop,
      vvh: vv.height,
      focused: document.activeElement === el,
      onTop: top === el || (top !== null && el.contains(top)) || (top !== null && top.closest("label") === el.closest("label")),
      coveredBy: top ? `${top.tagName.toLowerCase()}[${(top as HTMLElement).dataset.testid ?? ""}]` : "none",
    };
  }, testid);
  expect(r, `${testid} exists`).not.toBeNull();
  expect(r!.focused, `${testid} focused`).toBe(true);
  expect(r!.top, `${testid} top`).toBeGreaterThanOrEqual(0);
  expect(r!.bottom, `${testid} bottom within vvh ${r!.vvh}`).toBeLessThanOrEqual(r!.vvh + 0.5);
  expect(r!.onTop, `${testid} covered by ${r!.coveredBy}`).toBe(true);
}

test.describe("PHUIPOL2 launch sheet with the keyboard up", () => {
  test("390x844 shrunk to a 480 px visual viewport: the focused directory and first-prompt fields stay visible and uncovered", async ({ page }) => {
    await page.setViewportSize({ width: W, height: SCREEN_H });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [
            {
              id: TERM_ID,
              harness: "omp",
              cwd: "/synthetic",
              started_unix: 1760000000,
              resume_sid: null,
              pane_pid: 1,
              cols: 120,
              rows: 40,
              bracket_paste_flag: false,
              pane_dead: false,
              exit_code: null,
              grid_owner: null,
              conf_version: 1,
              anchor_pid: null,
              stale: false,
              session_id: null,
              state: "working",
              blocked: false,
            },
          ],
        }),
      });
    });
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator('[data-testid="hub-row"]').first()).toBeVisible({ timeout: 20_000 });
    await page.locator('[data-testid="hub-new"]').click();
    await expect(page.locator('[data-testid="launch-dialog"]')).toBeVisible();

    await shrink(page, KB_H);
    await page.locator('[data-testid="launch-cwd"]').fill("/synthetic/project");
    await page.locator('[data-testid="launch-cwd"]').focus();
    await page.waitForTimeout(300);
    await visibleAndUncovered(page, "launch-cwd");

    // The footer itself is still in view with the keyboard up (it is the primary action).
    await page.locator('[data-testid="launch-review"]').click();
    await expect(page.locator('[data-testid="launch-confirm-view"]')).toBeVisible();
    await page.locator('[data-testid="launch-first-prompt"]').focus();
    await page.waitForTimeout(300);
    await visibleAndUncovered(page, "launch-first-prompt");
  });
});
