import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal } from "./fixtures/fake-tap.mjs";

// HUBEND -- "End all live" ends the live terminals of the FILTERED view only,
// behind a typed END token. Chromium, fake tap, synthetic rows.

const OMP_A = "t-e2e-omp-a";
const OMP_B = "t-e2e-omp-b";
const CLAUDE = "t-e2e-claude";
const DEAD = "t-e2e-dead";
const id = (t: string) => `[data-testid="${t}"]`;

function row(termId: string, o: Record<string, unknown> = {}) {
  return {
    id: termId,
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
    ...o,
  };
}

async function setup(page: Page, failId?: string): Promise<string[]> {
  const kills: string[] = [];
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        terms: [
          row(OMP_A),
          row(OMP_B),
          row(CLAUDE, { harness: "claude" }),
          row(DEAD, { pane_dead: true, exit_code: 0 }),
        ],
      }),
    });
  });
  await page.route("**/api/terms/*/kill", (route) => {
    const m = /\/api\/terms\/([^/]+)\/kill/.exec(route.request().url());
    const tid = m ? m[1] : "";
    kills.push(tid);
    if (tid === failId) {
      return route.fulfill({
        status: 500,
        contentType: "application/json",
        body: JSON.stringify({ title: "Runner down", detail: "runner down" }),
      });
    }
    return route.fulfill({ status: 200, contentType: "application/json", body: "{}" });
  });
  return kills;
}

async function confirmEnd(page: Page): Promise<void> {
  const dlg = page.getByRole("dialog");
  await expect(dlg).toBeVisible({ timeout: 5_000 });
  await expect(dlg).toContainText("2");
  const go = dlg.locator(".confirm__go");
  await expect(go).toBeDisabled();
  await dlg.getByLabel("confirmation token").fill("END");
  await expect(go).toBeEnabled();
  await go.click();
}

test.describe("HUBEND End all live", () => {
  test("ends only the filtered live rows, never the hidden or ended ones", async ({ page }) => {
    const kills = await setup(page);
    await page.goto(`${BASE}/terminals?harness=omp`);
    await expect(page.locator(id("hub-end-all"))).toBeEnabled({ timeout: 20_000 });
    await page.locator(id("hub-end-all")).click();
    await confirmEnd(page);
    await expect.poll(() => kills.length, { timeout: 10_000 }).toBe(2);
    await page.waitForTimeout(300);
    expect([...kills].sort()).toEqual([OMP_A, OMP_B]);
  });

  test("a failed kill is reported with the ended and failed counts", async ({ page }) => {
    const kills = await setup(page, OMP_B);
    await page.goto(`${BASE}/terminals?harness=omp`);
    await expect(page.locator(id("hub-end-all"))).toBeEnabled({ timeout: 20_000 });
    await page.locator(id("hub-end-all")).click();
    await confirmEnd(page);
    await expect(page.getByText(/Ended 1 of 2; 1 failed/)).toBeVisible({ timeout: 10_000 });
    expect(kills.sort()).toEqual([OMP_A, OMP_B]);
  });

  for (const vp of [
    { width: 360, height: 640 },
    { width: 390, height: 844 },
  ]) {
    // PHUIHUB: on a phone End all live is not an in-flow bar; it is the first row of the header's More sheet.
    test(`phone ${vp.width}x${vp.height}: End all live is a 48 px sheet row inside the viewport, no overflow`, async ({ page }) => {
      await page.setViewportSize(vp);
      await setup(page);
      await page.goto(`${BASE}/terminals`);
      await expect(page.locator(id("hub-row")).first()).toBeVisible({ timeout: 20_000 });
      await expect(page.locator(id("hub-end-all"))).toHaveCount(0);
      await page.locator(id("hub-menu")).click();
      const btn = page.locator(id("hub-end-all"));
      await expect(btn).toBeVisible({ timeout: 20_000 });
      await expect(btn).toContainText(/^End all live \(\d+\)$/);
      const box = await btn.boundingBox();
      expect(box).not.toBeNull();
      expect(box!.height).toBeGreaterThanOrEqual(47.5);
      expect(box!.width).toBeGreaterThanOrEqual(43.5);
      expect(box!.x).toBeGreaterThanOrEqual(0);
      expect(box!.x + box!.width).toBeLessThanOrEqual(vp.width + 0.5);
      const doc = await page.evaluate(() => document.documentElement.scrollWidth);
      expect(doc).toBeLessThanOrEqual(vp.width);
    });
  }
});
