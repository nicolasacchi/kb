import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID } from "./fixtures/fake-tap.mjs";

// PALE2E - the phone command helper (the Commands sheet, opened from More) at a
// Pixel-class viewport with a coarse pointer. These run in the default
// `chromium` project through test.use (the PHONE_SPEC projects are matched by
// file name in playwright.config.ts and are not extended). Transport is the
// fake tap; the catalogue is stubbed with synthetic labels.

type DriveCall = { op: string; json: Record<string, unknown> | null };
type Stats = { drive: DriveCall[] };

test.use({
  viewport: { width: 412, height: 915 },
  deviceScaleFactor: 2.625,
  hasTouch: true,
  isMobile: true,
});

const catalogue = {
  rev: 3,
  harnesses: {
    claude: {
      groups: [
        {
          id: "pp-claude",
          label: "Phone claude",
          origin: "default",
          items: [
            { id: "p1", kind: "command", label: "/pp-compact", text: "/pp-compact", mode: "paste", origin: "default" },
            { id: "p2", kind: "command", label: "/pp-clear", text: "/pp-clear", mode: "paste", origin: "default" },
          ],
        },
      ],
    },
    omp: {
      groups: [
        {
          id: "pp-omp",
          label: "Phone omp",
          origin: "default",
          items: [{ id: "q1", kind: "command", label: "/pp-omp-only", text: "/pp-omp-only", mode: "paste", origin: "default" }],
        },
      ],
    },
  },
};

const SHEET = '[data-testid="kb-drive-cmdsheet"]';
// PHUI-TERM: there is no Cmds key, and the panels have no Commands tab. The More sheet's Commands row opens the same sheet (a held / does too).
const MORE = '[data-testid="kb-term-phone-more"]';
const COMMANDS_ROW = '[data-testid="kb-term-more-commands"]';
const VP = "[data-kb-term-viewport]";

async function openPhone(page: Page, harness: string): Promise<Stats> {
  await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "1"));
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 300, drive: true, harness })) as Stats;
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
  await page.route("**/api/terms/commands", (route) => route.fulfill({ json: catalogue }));
  await page.goto(`${BASE}/sessions/${SID}`);
  await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 15_000 });
  await page.locator('[data-testid="continue-in-terminal"]').click();
  await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(MORE)).toBeVisible();
  return stats;
}

async function openCommands(page: Page): Promise<void> {
  // Locator taps wait for the slide-in of the More panel to settle before they press.
  await page.locator(MORE).tap();
  await expect(page.locator(COMMANDS_ROW)).toBeVisible();
  await page.locator(COMMANDS_ROW).tap();
}

async function tapCentre(page: Page, sel: string): Promise<void> {
  const b = (await page.locator(sel).first().boundingBox())!;
  await page.touchscreen.tap(b.x + b.width / 2, b.y + b.height / 2);
}

const labels = (page: Page) => page.locator(`${SHEET} [data-testid="kb-cmdp-row"] .kb-cmdp__label`);

/**
 * Two taps less than about 300 ms apart are ONE double tap to the browser, wherever on the page the second
 * one lands (its `click` has `detail` 2). The Commands row of More and the sheet's search field are tapped one
 * after the other, and a double tap on an EMPTY field gives it the focus and no caret: nothing typed after
 * it arrives. A reader's second tap is not that fast: the test waits the window out before it taps the field.
 */
const DOUBLE_TAP_MS = 400;

test.describe("PALE2E phone commands sheet", () => {
  test("no header Commands button; the More sheet's Commands row opens the claude rows and a tap pastes once, no Enter", async ({ page }) => {
    const stats = await openPhone(page, "claude");
    await expect(page.locator('[data-testid="kb-term-commands-btn"]')).toHaveCount(0);
    await expect(page.locator(SHEET)).toHaveCount(0);

    await openCommands(page);
    await expect(page.locator(SHEET)).toBeVisible();
    await expect(labels(page)).toHaveText(["/pp-compact", "/pp-clear"]);
    await expect(page.locator(`${SHEET} [data-testid="kb-cmdp-row"]`, { hasText: "/pp-omp-only" })).toHaveCount(0);

    await tapCentre(page, `${SHEET} [data-testid="kb-cmdp-row"]`);
    await expect.poll(() => stats.drive.map((c) => c.op)).toEqual(["paste"]);
    expect(stats.drive[0].json).toEqual({ text: "/pp-compact" });
    await expect(page.locator(SHEET)).toHaveCount(0);
  });

  test("on an omp terminal only the omp rows render", async ({ page }) => {
    await openPhone(page, "omp");
    await openCommands(page);
    await expect(page.locator(SHEET)).toBeVisible();
    await expect(labels(page)).toHaveText(["/pp-omp-only"]);
  });

  test("the Close button dismisses the sheet without sending anything", async ({ page }) => {
    const stats = await openPhone(page, "claude");
    await openCommands(page);
    await expect(page.locator(SHEET)).toBeVisible();
    await tapCentre(page, '[data-testid="kb-drive-cmdsheet-close"]');
    await expect(page.locator(SHEET)).toHaveCount(0);
    await page.waitForTimeout(300);
    expect(stats.drive).toHaveLength(0);
  });

  // It used to start empty: the panels' Commands tab was where an unsent search waited. That tab is gone, and what it
  // kept, this sheet keeps.
  test("Escape inside the sheet closes it, and a reopen has the unsent search until a command is sent", async ({ page }) => {
    const stats = await openPhone(page, "claude");
    await openCommands(page);
    await expect(page.locator(SHEET)).toBeVisible();
    const search = page.getByRole("combobox", { name: "Search commands" });
    await page.waitForTimeout(DOUBLE_TAP_MS);
    await tapCentre(page, `${SHEET} input[type="search"]`);
    await expect(search).toBeFocused();
    await page.keyboard.type("clear");
    await expect(search).toHaveValue("clear");
    await expect(labels(page)).toHaveText(["/pp-clear"]);

    await page.keyboard.press("Escape");
    await expect(page.locator(SHEET)).toHaveCount(0);

    await openCommands(page);
    await expect(page.locator(SHEET)).toBeVisible();
    await expect(search).toHaveValue("clear");
    await expect(labels(page)).toHaveText(["/pp-clear"]);
    expect(stats.drive).toHaveLength(0);

    await tapCentre(page, `${SHEET} [data-testid="kb-cmdp-row"]`);
    await expect.poll(() => stats.drive.map((c) => c.json)).toEqual([{ text: "/pp-clear" }]);
    await expect(page.locator(SHEET)).toHaveCount(0);
    await openCommands(page);
    await expect(search).toHaveValue("");
    await expect(labels(page)).toHaveCount(2);
  });
});
