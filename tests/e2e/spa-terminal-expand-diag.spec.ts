import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID } from "./fixtures/fake-tap.mjs";

// PALE2E - the phone command helper (the key bar's Cmds key and its sheet) at a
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
// PHUI-TERM: there is no Cmds key. The More sheet's Commands row opens the same sheet (a held / does too).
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
  // Under the 860 px breakpoint the session sections start collapsed.
  await page.locator('[data-testid="session-sec-terminal"] > summary').click();
  await expect(page.locator('[data-testid="kb-terminal-slot"]')).toBeVisible({ timeout: 15_000 });
  await page.locator('[data-testid="kb-term-open"]').click();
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

for (const harness of ["claude", "omp"]) {
  test(`DIAG ${harness} typing into the commands search`, async ({ page }) => {
    await openPhone(page, harness);
    await openCommands(page);
    await expect(page.locator(SHEET)).toBeVisible();
    await page.evaluate(() => {
      const w = window as unknown as { __d: string[] };
      w.__d = [];
      for (const t of ["keydown", "beforeinput", "input", "focusin", "focusout"]) {
        window.addEventListener(
          t,
          (e) => {
            const tg = e.target as HTMLElement;
            w.__d.push(`${t}:${(e as KeyboardEvent).key ?? ""}:${tg.tagName}.${tg.className}`);
            if (t === "keydown") setTimeout(() => w.__d.push(`  prevented=${e.defaultPrevented}`), 0);
          },
          true,
        );
      }
    });
    await tapCentre(page, `${SHEET} input[type="search"]`);
    for (const ch of "cl") await page.keyboard.press(ch);
    console.log("DIAG", harness, JSON.stringify(await page.evaluate(() => (window as unknown as { __d: string[] }).__d)));
    console.log("DIAG", harness, "val", await page.evaluate(() => (document.querySelector(".kb-cmdp__search") as HTMLInputElement | null)?.value));
  });
}
