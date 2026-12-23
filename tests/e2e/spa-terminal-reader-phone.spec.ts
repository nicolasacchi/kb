import { test, expect, type Page } from "@playwright/test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX, announceCapture, beatSession, mockLiveView, type LiveView } from "./fixtures/conv-view-mock";
import { MORE_ROW, closeMore, openMore } from "./fixtures/phone-more";
import { PHONE_CONV, PHONE_CONVERSATION, READER, READER_CLOSE, READER_FONT_KEY, READER_SCROLL, openPhoneReader, turnsSettled } from "./fixtures/reader";

// READER on the phone (390x844, touch). What the other phone specs of the view do not pin:
//   slot     a terminal with a conversation to read has the Conversation icon in its title bar and Read
//            mode as a More row; any other terminal keeps Read mode in the bar and has no such row;
//   close    a permission question and the answer to it do not close the view, and the question shows
//            whole above the dock;
//   options  "Text size and copy" opens a row over the bar (Smaller, the size, Larger, Copy conversation,
//            X) with the desktop reader's key and limits, and no press takes the keyboard from the proxy.
// Opening, the four ways out, sends, the keyboard and the lack of room are in spa-terminal-convview-cvphone,
// -phone2 and -type. The `/view` read is mocked with SYNTHETIC turns; the xterm, the sheet and the dock
// are real. CHROMIUM only (a real phone is the operator's by-hand pass).

interface Stats {
  inputs: string[];
  drive: Array<{ op: string; json: Record<string, unknown> | null }>;
  setBlocked(on: boolean, tool?: string): void;
}

const VP = "[data-kb-term-viewport]";
const PROXY = "[data-kb-term-input]";
const TURN = '[data-testid="convview-turn"]';
const READ_MODE = '[data-testid="kb-term-phone-mode"]';
const OPTIONS = '[data-testid="convview-options"]';
const OPTIONS_ROW = '[data-testid="convview-options-row"]';
const id = (t: string): string => `[data-testid="${t}"]`;

async function openPhone(page: Page, harness: string, turns = 24): Promise<{ stats: Stats; view: LiveView }> {
  await installCloseWatcherStub(page);
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness,
    tailText: BOX,
    drive: true,
    viewer: "ws-e2eviewer01",
  })) as unknown as Stats;
  const view = await mockLiveView(page, turns);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(".kb-drive")).toBeVisible();
  return { stats, view };
}

test.describe("READER phone 390x844", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("slot: a Claude terminal has Conversation in the bar and Read mode as a More row; the Icon guide names it", async ({ page }) => {
    await openPhone(page, "claude");
    await expect(page.locator(PHONE_CONVERSATION)).toBeVisible();
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "false");
    await expect(page.locator(READ_MODE)).toHaveCount(0);
    // Never a fifth button in the bar (the switcher, where the page has one, is the fourth).
    expect(await page.locator(".kb-term-phone__bar button").count()).toBeLessThanOrEqual(4);
    const box = (await page.locator(PHONE_CONVERSATION).boundingBox())!;
    expect(box.width).toBeGreaterThanOrEqual(43.5);
    expect(box.height).toBeGreaterThanOrEqual(43.5);
    await openMore(page);
    await expect(page.locator(MORE_ROW.read)).toBeVisible();
    await page.locator(MORE_ROW.guide).tap();
    await expect(page.locator(id("kb-term-icon-guide"))).toContainText("Conversation");
  });

  test("slot: a terminal with no conversation to read keeps Read mode in the bar and has no Read mode row", async ({ page }) => {
    await openPhone(page, "codex");
    await expect(page.locator(READ_MODE)).toBeVisible();
    await expect(page.locator(PHONE_CONVERSATION)).toHaveCount(0);
    expect(await page.locator(".kb-term-phone__bar button").count()).toBeLessThanOrEqual(4);
    await openMore(page);
    await expect(page.locator(MORE_ROW.fit)).toBeVisible();
    await expect(page.locator(MORE_ROW.read)).toHaveCount(0);
    await closeMore(page);
  });

  test("close: a permission question does not close the view and shows whole above the dock; the answer to it does not close it either", async ({ page }) => {
    // The live-status poll is 10 s: the fake's row is picked up on the next one.
    test.setTimeout(90_000);
    const { stats } = await openPhone(page, "claude");
    await openPhoneReader(page);
    stats.setBlocked(true, "Bash");
    const bar = page.locator(id("kb-drive-choicebar"));
    await expect(bar).toBeVisible({ timeout: 30_000 });
    await expect(page.locator(id("kb-drive-choice-caption"))).toHaveText("Waiting on you: Bash");
    await page.waitForTimeout(400);
    // Still the open view to its icon; whatever of it is drawn ends above the question.
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(READER)).toHaveCount(1);
    const g = await page.evaluate((sel) => {
      const conv = document.querySelector(sel.conv)?.getBoundingClientRect() ?? null;
      const choice = document.querySelector(sel.choice)!.getBoundingClientRect();
      return { convBottom: conv && conv.height > 0 ? conv.bottom : null, choiceTop: choice.top, choiceBottom: choice.bottom, inner: window.innerHeight };
    }, { conv: PHONE_CONV, choice: id("kb-drive-choicebar") });
    if (g.convBottom !== null) expect(g.convBottom, JSON.stringify(g)).toBeLessThanOrEqual(g.choiceTop + 1);
    expect(g.choiceBottom, JSON.stringify(g)).toBeLessThanOrEqual(g.inner + 1);

    await page.locator(id("kb-drive-choice-y")).click();
    await expect.poll(() => stats.drive.map((c) => c.op)).toContain("keys");
    await page.waitForTimeout(400);
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
    stats.setBlocked(false);
    await expect(bar).toBeHidden({ timeout: 30_000 });
    await expect(page.locator(PHONE_CONV)).toBeVisible({ timeout: 8_000 });
  });

  test("options: Text size and copy opens a row over the bar; the size moves between 10 and 28 under the desktop reader's key; Copy conversation copies; no press takes the keyboard", async ({ page, context }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await openPhone(page, "claude");
    await openPhoneReader(page);
    await page.locator(PROXY).focus();
    const px = (): Promise<number> => page.locator(TURN).first().evaluate((e) => Number.parseFloat(getComputedStyle(e).fontSize));
    const stored = (): Promise<string | null> => page.evaluate((k) => window.localStorage.getItem(k), READER_FONT_KEY);
    const base = await px();
    expect(await stored()).toBeNull();

    await expect(page.locator(OPTIONS_ROW)).toHaveCount(0);
    await page.locator(OPTIONS).tap();
    const row = page.locator(OPTIONS_ROW);
    await expect(row).toBeVisible();
    for (const t of ["convview-font-down", "convview-font-size", "convview-font-up", "convview-copy-all", "convview-options-close"]) {
      const b = (await row.locator(id(t)).boundingBox())!;
      expect(b.height, t).toBeGreaterThanOrEqual(43.5);
      expect(b.x + b.width, `${t} inside the phone`).toBeLessThanOrEqual(390.5);
    }
    // No full-screen button on the phone: its title bar stays.
    await expect(page.locator(id("convview-full"))).toHaveCount(0);

    const readout = Number(((await row.locator(id("convview-font-size")).innerText()).match(/\d+/) ?? ["0"])[0]);
    await row.locator(id("convview-font-up")).tap();
    await row.locator(id("convview-font-up")).tap();
    await expect(row.locator(id("convview-font-size"))).toContainText(String(readout + 2));
    expect(await stored()).toBe(String(readout + 2));
    await expect.poll(px).toBeGreaterThan(base);
    for (let i = 0; i < 30 && (await row.locator(id("convview-font-up")).isEnabled()); i += 1) await row.locator(id("convview-font-up")).tap();
    await expect(row.locator(id("convview-font-size"))).toContainText("28");
    for (let i = 0; i < 30 && (await row.locator(id("convview-font-down")).isEnabled()); i += 1) await row.locator(id("convview-font-down")).tap();
    await expect(row.locator(id("convview-font-size"))).toContainText("10");
    // The size itself goes back to the terminal's.
    await row.locator(id("convview-font-size")).tap();
    await expect(row.locator(id("convview-font-size"))).toContainText(String(readout));
    expect(await stored()).toBeNull();
    await expect.poll(px).toBe(base);

    // Every loaded turn (it opens on the newest ones), and a toast that says how many.
    await row.locator(id("convview-copy-all")).tap();
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toContain("synthetic answer 23.");
    const copied = await page.evaluate(() => navigator.clipboard.readText());
    const heads = (copied.match(/^\*\*(You|Claude)\*\*/gm) ?? []).length;
    expect(heads).toBe(await page.locator(TURN).count());
    await expect(page.getByText(new RegExp(`^Copied ${heads} turns`))).toBeVisible();

    await row.locator(id("convview-options-close")).tap();
    await expect(row).toHaveCount(0);
    await expect(page.locator(READER_CLOSE)).toBeVisible();
    await expect(page.locator(PROXY), "the typing proxy kept the keyboard through every press").toBeFocused();
    await expect(page.locator(PHONE_CONV)).toBeVisible();
  });

  test("scroll: a turn that arrives while the reader is scrolled up does not move the text under the finger", async ({ page, request }) => {
    const { view } = await openPhone(page, "claude", 40);
    await beatSession(request, "start");
    await openPhoneReader(page);
    const sc = page.locator(READER_SCROLL);
    await sc.evaluate((e) => {
      e.scrollTop = Math.round(e.scrollHeight / 3);
    });
    await turnsSettled(page);
    const place = () =>
      page.evaluate((sel) => {
        const list = document.querySelector(sel.scroll)!.getBoundingClientRect();
        for (const t of document.querySelectorAll<HTMLElement>(sel.turn)) {
          const r = t.getBoundingClientRect();
          if (r.bottom > list.top + 4) return { turn: t.dataset.turn ?? "", offset: Math.round(r.top - list.top) };
        }
        return null;
      }, { scroll: READER_SCROLL, turn: TURN });
    const before = await place();
    expect(before).not.toBeNull();
    // The conversation grows and its capture lands: the open view reads it again, with no gesture from the reader.
    const reads = view.reads.length;
    view.grow(2);
    await announceCapture(request);
    await expect
      .poll(() => view.reads.slice(reads).some((q) => (new URLSearchParams(q).get("fields") ?? "").split(",").includes("turns")), { timeout: 45_000 })
      .toBe(true);
    await page.waitForTimeout(600);
    expect(await place()).toEqual(before);
    await expect(page.locator(PHONE_CONV)).toBeVisible();
    await beatSession(request, "end");
  });
});
