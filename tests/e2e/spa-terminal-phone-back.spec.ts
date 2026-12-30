import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX, mockView } from "./fixtures/convview-phone";
import { MORE_ROW, MORE_SHEET, openMore } from "./fixtures/phone-more";
import { PHONE_CONV, PHONE_CONVERSATION } from "./fixtures/reader";

// Back on a phone whose browser has no CloseWatcher (iOS): what is open over the terminal closes first, one layer
// for each Back, and only then the terminal. Runs on the phone projects (PHONE_SPEC in playwright.config.ts).
// Playwright cannot swipe: CloseWatcher is taken away and Back is the page's own `history.back()`, which is what
// the swipe does. On a real phone this is still to be tried by hand. Synthetic content only.

const VP = "[data-kb-term-viewport]";
const LIST = "#kb-term-switcher-sheet";
const LIST_BTN = '[data-testid="kb-term-phone-bar"] [data-testid="kb-term-switcher-btn"]';
const OTHER_ID = "t-e2e-other";

const back = (page: Page): Promise<void> => page.evaluate(() => history.back());
const steps = (page: Page): Promise<number> => page.evaluate(() => history.length);
const at = (page: Page): string => new URL(page.url()).pathname;
const onSheetEntry = (page: Page): Promise<boolean> =>
  page.evaluate(() => typeof (history.state as { kbSheet?: unknown } | null)?.kbSheet === "string");

const row = (id: string, cwd: string): Record<string, unknown> => ({
  id,
  harness: "omp",
  cwd,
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
  state: null,
  blocked: false,
});

/** From the Terminals page into the first of two terminals. */
async function openFromHub(page: Page): Promise<void> {
  await installFakeTerminal(page, { total: 300, seedLines: 300 });
  // Registered after the fake's own routes, so it is asked first.
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ terms: [row(TERM_ID, "/synthetic/one"), row(OTHER_ID, "/synthetic/two")] }),
    });
  });
  await page.goto(`${BASE}/terminals`);
  await page.locator(`[data-testid="hub-row"][data-term="${TERM_ID}"]`).click({ timeout: 20_000 });
  await expect(page.locator(VP)).toBeVisible({ timeout: 30_000 });
  await expect.poll(() => onSheetEntry(page)).toBe(true);
}

test.describe("Back without CloseWatcher @phone", () => {
  test.beforeEach(async ({ page }) => {
    await page.addInitScript(() => {
      delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
    });
  });

  test("More, then the conversation, then the terminal; the panels in the same way", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX, drive: true, viewer: "ws-e2eviewer01" });
    await mockView(page, 24);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    const length = await steps(page);

    await page.locator(PHONE_CONVERSATION).click();
    await expect(page.locator(PHONE_CONV)).toHaveCount(1, { timeout: 12_000 });
    await openMore(page);
    await page.locator(MORE_ROW.panels).click();
    const panels = page.locator('[data-testid="term-sheet"]');
    await expect(panels).toHaveAttribute("data-open", "1");
    await back(page);
    await expect(panels).toHaveAttribute("data-open", "0");
    await expect(page.locator(PHONE_CONV)).toHaveCount(1);

    await openMore(page);
    await back(page);
    await expect(page.locator(MORE_SHEET)).toHaveCount(0);
    await expect(page.locator(PHONE_CONV)).toHaveCount(1);

    await back(page);
    await expect(page.locator(PHONE_CONV)).toHaveCount(0);
    await expect(page.locator(VP)).toBeVisible();
    expect(at(page)).toBe(`/terminals/${TERM_ID}`);
    expect(await steps(page)).toBe(length);

    await back(page);
    await expect(page.locator(VP)).toHaveCount(0);
  });

  test("the Terminals list: a tap outside and a Back each close the list only", async ({ page }) => {
    await openFromHub(page);
    const length = await steps(page);
    await page.locator(LIST_BTN).click();
    await expect(page.locator(LIST)).toBeVisible();
    await page.locator(`[data-kb-scrim]:has(+ ${LIST})`).click({ position: { x: 20, y: 20 } });
    await expect(page.locator(LIST)).toHaveCount(0);
    // A close of the terminal would come one step later.
    await page.waitForTimeout(300);
    await expect(page.locator(VP)).toBeVisible();
    expect(at(page)).toBe(`/terminals/${TERM_ID}`);
    expect(await steps(page)).toBe(length);

    await page.locator(LIST_BTN).click();
    await expect(page.locator(LIST)).toBeVisible();
    await back(page);
    await expect(page.locator(LIST)).toHaveCount(0);
    await page.waitForTimeout(300);
    await expect(page.locator(VP)).toBeVisible();
    await back(page);
    await expect.poll(() => at(page)).toBe("/terminals");
  });

  test("another terminal chosen in the list opens, and Close lands on the Terminals page", async ({ page }) => {
    await openFromHub(page);
    await page.locator(LIST_BTN).click();
    await page.locator(`[data-testid="kb-term-switcher-row"][data-term="${OTHER_ID}"]`).click();
    await expect.poll(() => at(page)).toBe(`/terminals/${OTHER_ID}`);
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-term", OTHER_ID);
    await expect.poll(() => onSheetEntry(page)).toBe(true);
    await page.locator('[data-testid="kb-term-close"]').click({ timeout: 20_000 });
    await expect.poll(() => at(page)).toBe("/terminals");
    await expect(page.locator('[data-testid="hub-page"]')).toBeVisible();
  });
});
