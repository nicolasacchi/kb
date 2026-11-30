import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID } from "./fixtures/fake-tap.mjs";

// PHINPREF - the operator's switch for phone direct typing: the dock's in-terminal toggle, the
// Settings > Terminal checkbox, and the Shift+Enter key. Runs on the phone projects only (see
// playwright.config.ts) and, like the PHIN0 specs, on Android Chrome only (the IME behaviour of
// other browsers is measured by hand). The default stays OFF: nothing here seeds the pref.

type Stats = { inputs: string[] };

const VP = "[data-kb-term-viewport]";
const PROXY = "[data-kb-term-input]";

const typed = (stats: Stats): string =>
  stats.inputs
    .map((f) => JSON.parse(f) as { t: string; data?: string })
    .filter((m) => m.t === "input")
    .map((m) => m.data ?? "")
    .join("");

async function openPhone(page: Page): Promise<Stats> {
  const stats = (await installFakeTerminal(page, { total: 500, seedLines: 500 })) as Stats;
  await page.goto(`${BASE}/sessions/${SID}`);
  await page.locator('[data-testid="session-sec-terminal"] > summary').click();
  await expect(page.locator('[data-testid="kb-terminal-slot"]')).toBeVisible({ timeout: 15_000 });
  await page.locator('[data-testid="kb-term-open"]').click();
  await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  return stats;
}

async function tapGrid(page: Page): Promise<void> {
  const vis = (await page.locator(".kb-term-phone__watch").boundingBox())!;
  await page.touchscreen.tap(vis.x + 60, vis.y + 60);
}

test.describe("PHINPREF phone direct typing switch @phone", () => {
  test.beforeEach(({}, info) => {
    test.skip(info.project.name !== "chromium-pixel7", "Android Chrome only");
  });

  test("the dock toggle turns direct typing on and off with no reload", async ({ page }) => {
    const stats = await openPhone(page);
    await page.evaluate(() => ((window as unknown as { __kbNoReload?: boolean }).__kbNoReload = true));
    await expect(page.locator(PROXY)).toHaveCount(0);

    const toggle = page.locator('[data-testid="kb-drive-direct-toggle"]');
    await expect(toggle).toHaveText("Type directly");
    await toggle.tap();
    await expect(toggle).toHaveText("Use composer");
    await expect(page.locator(PROXY)).toHaveCount(1);

    await tapGrid(page);
    await expect(page.locator(PROXY)).toBeFocused();
    await page.keyboard.insertText("x");
    await expect.poll(() => typed(stats)).toBe("x");
    expect(await page.evaluate(() => (window as unknown as { __kbNoReload?: boolean }).__kbNoReload)).toBe(true);

    await toggle.tap();
    await expect(toggle).toHaveText("Type directly");
    await expect(page.locator(PROXY)).toHaveCount(0);
  });

  test("at 360x640 the switch shares the Fit row and the Watch pane keeps at least 200 px", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await openPhone(page);
    const fit = (await page.locator('[data-testid="kb-drive-fit"]').boundingBox())!;
    const tog = (await page.locator('[data-testid="kb-drive-direct-toggle"]').boundingBox())!;
    expect(Math.abs(tog.y - fit.y)).toBeLessThanOrEqual(2);
    expect(tog.height).toBeGreaterThanOrEqual(43.5);
    const watch = (await page.locator(".kb-term-phone__watch").boundingBox())!;
    expect(watch.height).toBeGreaterThanOrEqual(200);
  });

  test("Settings > Terminal switches it on and the terminal types", async ({ page }) => {
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = await res.json();
      await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
    });
    await page.goto(`${BASE}/settings#terminal`);
    const box = page.locator('[data-testid="settings-phone-direct"]');
    await expect(box).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('[data-testid="settings-phone-direct-caption"]')).toContainText("Experimental");
    await box.check();
    await expect(box).toBeChecked();

    const stats = await openPhone(page);
    await expect(page.locator(PROXY)).toHaveCount(1);
    await expect(page.locator('[data-testid="kb-drive-direct-toggle"]')).toHaveText("Use composer");
    await tapGrid(page);
    await expect(page.locator(PROXY)).toBeFocused();
    await page.keyboard.insertText("x");
    await expect.poll(() => typed(stats)).toBe("x");
  });

  test("the Shift+Enter key sends the CSI-u frame", async ({ page }) => {
    const stats = await openPhone(page);
    await page.locator('[data-testid="kb-drive-direct-toggle"]').tap();
    await expect(page.locator(PROXY)).toHaveCount(1);
    await page.locator('[data-testid="kb-drive-key-shift-enter"]').tap();
    await expect.poll(() => typed(stats)).toBe("\x1b[13;2u");
  });
});
