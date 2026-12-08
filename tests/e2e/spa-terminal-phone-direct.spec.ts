import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID } from "./fixtures/fake-tap.mjs";

// PHINPREF + PHIN3 - phone direct typing is ON by default with an explicit opt-out: the dock's
// in-terminal toggle, the Settings > Terminal checkbox, the Shift+Enter key and the
// Long message sheet. Runs on the phone projects only (see playwright.config.ts) and, like the
// PHIN0 specs, on Android Chrome only (the IME behaviour of other browsers is measured by hand).
// Nothing here seeds the pref: an absent key is ON, a stored "0" is OFF.

type Stats = { inputs: string[]; drive: { op: string; json: Record<string, unknown> | null }[] };

const PREF = "kb.term.phoneDirect";

const VP = "[data-kb-term-viewport]";
const PROXY = "[data-kb-term-input]";

const typed = (stats: Stats): string =>
  stats.inputs
    .map((f) => JSON.parse(f) as { t: string; data?: string })
    .filter((m) => m.t === "input")
    .map((m) => m.data ?? "")
    .join("");

async function openPhone(page: Page, query = ""): Promise<Stats> {
  const stats = (await installFakeTerminal(page, { total: 500, seedLines: 500, drive: true, viewer: "ws-e2eviewer01" })) as Stats;
  await openTerm(page, query);
  return stats;
}

async function openTerm(page: Page, query = ""): Promise<void> {
  await page.goto(`${BASE}/sessions/${SID}${query}`);
  await page.locator('[data-testid="session-sec-terminal"] > summary').click();
  await expect(page.locator('[data-testid="kb-terminal-slot"]')).toBeVisible({ timeout: 15_000 });
  await page.locator('[data-testid="kb-term-open"]').click();
  await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
}

async function tapGrid(page: Page): Promise<void> {
  const vis = (await page.locator(".kb-term-phone__watch").boundingBox())!;
  await page.touchscreen.tap(vis.x + 60, vis.y + 60);
}

const stored = (page: Page): Promise<string | null> => page.evaluate((k) => window.localStorage.getItem(k), PREF);

test.describe("PHIN3 phone direct typing by default @phone", () => {
  test.beforeEach(({}, info) => {
    test.skip(info.project.name !== "chromium-pixel7", "Android Chrome only");
  });

  test("fresh storage: the proxy types straight in, the inline composer is not in the DOM", async ({ page }) => {
    const stats = await openPhone(page);
    await expect(page.locator(PROXY)).toHaveCount(1);
    await expect(page.locator('[data-testid="kb-drive-composer"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="kb-drive-key-long"]')).toBeVisible();
    await tapGrid(page);
    await expect(page.locator(PROXY)).toBeFocused();
    await page.keyboard.insertText("x");
    await expect.poll(() => typed(stats)).toBe("x");
    expect(await stored(page)).toBeNull();
  });

  test("the dock toggle opts out with no reload, and a reload keeps it off", async ({ page }) => {
    await openPhone(page);
    await page.evaluate(() => ((window as unknown as { __kbNoReload?: boolean }).__kbNoReload = true));
    const toggle = page.locator('[data-testid="kb-drive-direct-toggle"]');
    // PHUI-TERM: a pinned key with ONE stable name; aria-pressed says whether typing goes straight in.
    await expect(toggle).toHaveAttribute("aria-label", "Type directly in the terminal");
    await expect(toggle).toHaveAttribute("aria-pressed", "true");
    await toggle.tap();
    await expect(toggle).toHaveAttribute("aria-pressed", "false");
    await expect(toggle).toHaveAttribute("aria-label", "Type directly in the terminal");
    await expect(page.locator(PROXY)).toHaveCount(0);
    await expect(page.locator('[data-testid="kb-drive-composer"]')).toHaveCount(1);
    await expect(page.locator('[data-testid="kb-drive-key-long"]')).toHaveCount(0);
    expect(await page.evaluate(() => (window as unknown as { __kbNoReload?: boolean }).__kbNoReload)).toBe(true);
    expect(await stored(page)).toBe("0");

    await openTerm(page);
    await expect(page.locator(PROXY)).toHaveCount(0);
    await expect(page.locator('[data-testid="kb-drive-composer"]')).toHaveCount(1);

    await page.locator('[data-testid="kb-drive-direct-toggle"]').tap();
    await expect(page.locator(PROXY)).toHaveCount(1);
    expect(await stored(page)).toBeNull();
  });

  test("?direct=0 opts out and is stripped, a reload stays off, ?direct=1 turns it back on", async ({ page }) => {
    await openPhone(page, "?direct=0");
    await expect(page.locator(PROXY)).toHaveCount(0);
    expect(await stored(page)).toBe("0");
    expect(page.url()).not.toContain("direct=");
    await openTerm(page);
    await expect(page.locator(PROXY)).toHaveCount(0);
    await openTerm(page, "?direct=1");
    await expect(page.locator(PROXY)).toHaveCount(1);
    expect(await stored(page)).toBeNull();
    expect(page.url()).not.toContain("direct=");
  });

  test("the Long key opens the composer in a sheet; Send is one REST paste, then the sheet closes with an empty draft", async ({ page }) => {
    const stats = await openPhone(page);
    await page.locator('[data-testid="kb-drive-key-long"]').tap();
    const sheet = page.locator('[data-testid="kb-drive-long"]');
    await expect(sheet).toBeVisible();
    await sheet.locator('[data-testid="kb-drive-input"]').fill("a long message");
    await sheet.locator('[data-testid="kb-drive-send"]').tap();
    await expect.poll(() => stats.drive.filter((c) => c.op === "paste").length).toBe(1);
    await expect(sheet).toHaveCount(0);
    await page.locator('[data-testid="kb-drive-key-long"]').tap();
    await expect(page.locator('[data-testid="kb-drive-input"]')).toHaveValue("");
  });

  test("Settings > Terminal: ticked by default, honest caption, unticking opts out", async ({ page }) => {
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = await res.json();
      await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
    });
    await page.goto(`${BASE}/settings#terminal`);
    const box = page.locator('[data-testid="settings-phone-direct"]');
    await expect(box).toBeVisible({ timeout: 15_000 });
    await expect(box).toBeChecked();
    await expect(page.locator('[data-testid="settings-phone-direct-caption"]')).not.toContainText("Experimental");
    await box.uncheck();
    expect(await stored(page)).toBe("0");
    const stats = await openPhone(page);
    await expect(page.locator(PROXY)).toHaveCount(0);
    expect(typed(stats)).toBe("");
  });

  test("the Shift+Enter key sends the CSI-u frame", async ({ page }) => {
    const stats = await openPhone(page);
    await expect(page.locator(PROXY)).toHaveCount(1);
    await page.locator('[data-testid="kb-drive-key-shift-enter"]').tap();
    await expect.poll(() => typed(stats)).toBe("\x1b[13;2u");
  });

  test("at 360x640 Type directly is the 44 px key pinned at the left of the key bar and the Watch pane keeps at least 200 px", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await openPhone(page);
    const tog = (await page.locator('[data-testid="kb-drive-direct-toggle"]').boundingBox())!;
    const bar = (await page.locator('[data-testid="kb-drive-keybar"]').boundingBox())!;
    expect(Math.abs(tog.x - bar.x)).toBeLessThanOrEqual(2);
    expect(tog.height).toBeGreaterThanOrEqual(43.5);
    expect(tog.width).toBeGreaterThanOrEqual(43.5);
    // There is no Fit row in the dock any more: Fit is a row of the More sheet.
    await expect(page.locator('[data-testid="kb-drive-fit"]')).toHaveCount(0);
    const watch = (await page.locator(".kb-term-phone__watch").boundingBox())!;
    expect(watch.height).toBeGreaterThanOrEqual(200);
  });
});
