import { test, expect, type Locator, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX, announceCapture, mockLiveView, type LiveView } from "./fixtures/conv-view-mock";
import { READER, openPhoneReader, openReader, seedReaderMode, turnsSettled } from "./fixtures/reader";

// New since you looked: the operator reads a conversation to its end, leaves the terminal, turns arrive, and on the
// way back a line stands before the first new one with their number; a control goes there; the Terminals page says
// the terminal finished meanwhile. The `/view` read is mocked with SYNTHETIC turns. CHROMIUM only.

const HUB = `${BASE}/terminals`;
const TURNS = 24;
const id = (t: string): string => `[data-testid="${t}"]`;
const line = (page: Page): Locator => page.locator(id("convview-since"));
const go = (page: Page): Locator => page.locator(id("convview-since-go"));
const turnId = (n: number): string => `t-${String(n).padStart(12, "0")}`;

async function terminal(page: Page): Promise<LiveView> {
  await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX, drive: true });
  return mockLiveView(page, TURNS);
}

/** The session's turn ends now: what the live rows say from the next read on. */
async function finishNow(page: Page): Promise<void> {
  const since = Math.ceil(Date.now() / 1000);
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      json: {
        sessions: [
          {
            session_id: SID,
            harness: "claude",
            holder: "human",
            state: "waiting",
            source: "hook",
            confidence: "observed",
            since_unix: since,
            since_secs: 0,
            resume: "",
            blocked: false,
            term: TERM_ID,
          },
        ],
      },
    }),
  );
}

/** Every loaded turn is there and the newest one is in sight: the operator has seen it all. */
async function readToTheEnd(page: Page): Promise<void> {
  await expect(page.locator(READER)).toBeVisible();
  await turnsSettled(page);
  await expect(page.locator(id("convview-latest"))).toHaveCount(0);
}

/** What this browser keeps of the last look: its moment and its newest turn. */
const mark = (page: Page): Promise<string> => page.evaluate(() => window.localStorage.getItem("kb-term-looked") ?? "");

/** They have looked for long enough: what this browser keeps names turn `n`, the newest one. */
async function looked(page: Page, n: number): Promise<void> {
  await expect.poll(() => mark(page), { timeout: 20_000 }).toContain(turnId(n));
}

/** The page's clock goes on by more than a glance elsewhere may take: the way back begins a new visit. */
async function stayAway(page: Page): Promise<void> {
  await page.evaluate(() => {
    const now = Date.now.bind(Date);
    Date.now = () => now() + 61_000;
  });
}

/** `n` new turns, the first one is turn `first`: the line, its place and its number. */
async function expectLine(page: Page, first: number, n: number): Promise<void> {
  await expect(line(page)).toHaveText(`New since you looked: ${n} turns`, { timeout: 20_000 });
  expect(await line(page).evaluate((el) => el.nextElementSibling?.getAttribute("data-turn"))).toBe(turnId(first));
}

/** The view opened at its end; the control goes up to the line and is gone once the line shows. */
async function expectJump(page: Page, n: number): Promise<void> {
  await expect(line(page)).not.toBeInViewport();
  await expect(go(page)).toHaveAccessibleName(`${n} new turns since you looked. Go to the first`);
  await go(page).click();
  await expect(line(page)).toBeInViewport();
  await expect(go(page)).toHaveCount(0);
  await expect(page.locator(id("convview-latest"))).toBeVisible();
}

test.describe("new since you looked, desktop", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("leave, two turns arrive, come back: the line and its number; the next time it stands before the next ones, and the control goes there", async ({ page, request }) => {
    test.setTimeout(120_000);
    await seedReaderMode(page, "pane");
    const view = await terminal(page);
    await page.goto(`${HUB}/${TERM_ID}`);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await openReader(page);
    await readToTheEnd(page);
    await expect(line(page), "a first visit has nothing to compare with").toHaveCount(0);
    await expect(go(page)).toHaveCount(0);
    await looked(page, TURNS - 1);

    const leave = async (): Promise<void> => {
      const last = await mark(page);
      await page.locator(id("hub-rail-all")).click();
      await expect(page).toHaveURL(HUB);
      // The address changes first. The look ends when the terminal is out of sight, and that moment is kept too:
      // only then may the clock go on, or the time away counts from after it.
      await expect.poll(() => mark(page)).not.toBe(last);
    };
    const back = async (): Promise<void> => {
      await page.locator(`${id("hub-row")}[data-term="${TERM_ID}"]`).click();
      await expect(page).toHaveURL(`${HUB}/${TERM_ID}`);
      await expect(page.locator(READER)).toBeVisible({ timeout: 20_000 });
    };

    await leave();
    await expect(page.locator(id("hub-since"))).toHaveCount(0);
    await finishNow(page);
    view.grow(2);
    await announceCapture(request);
    await expect(page.locator(id("hub-since"))).toHaveText(/^finished .+, not looked at here since$/, { timeout: 30_000 });
    await stayAway(page);
    await back();
    await expectLine(page, TURNS, 2);
    await readToTheEnd(page);
    await looked(page, TURNS + 1);

    await leave();
    view.grow(14);
    await announceCapture(request);
    await stayAway(page);
    await back();
    await expectLine(page, TURNS + 2, 14);
    await expectJump(page, 14);
  });
});

test.describe("new since you looked, phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("after a reload too: the row says it in a line of its own, and the control loads the turns up to the line and goes there", async ({ page }) => {
    test.setTimeout(120_000);
    await installCloseWatcherStub(page);
    const view = await terminal(page);
    const open = async (): Promise<void> => {
      await page.goto(`${HUB}/${TERM_ID}`);
      await expect(page.locator("[data-kb-term-viewport]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
      await openPhoneReader(page);
    };
    await open();
    await readToTheEnd(page);
    await expect(line(page)).toHaveCount(0);
    await looked(page, TURNS - 1);

    await page.goto(HUB);
    await finishNow(page);
    view.grow(14, new Date().toISOString());
    const news = page.locator(id("hub-since"));
    await expect(news).toHaveText(/^finished .+, not looked at here since$/, { timeout: 30_000 });
    const box = (await news.boundingBox())!;
    expect(box.x + box.width).toBeLessThanOrEqual(390);

    await open();
    // Opened on the newest turns only: all of them are new, and the first new one is not loaded yet.
    await expect(go(page)).toHaveAccessibleName(/^\d+\+ new turns since you looked\. Go to the first$/);
    await expect(line(page)).toHaveCount(0);
    const button = (await go(page).boundingBox())!;
    expect(button.width).toBeGreaterThanOrEqual(43.5);
    expect(button.height).toBeGreaterThanOrEqual(43.5);
    await go(page).click();
    await expectLine(page, TURNS, 14);
    await expect(line(page)).toBeInViewport();
    await expect(go(page)).toHaveCount(0);
  });
});
