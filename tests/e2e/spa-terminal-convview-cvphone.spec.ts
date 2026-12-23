import { test, expect, type Page } from "@playwright/test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { touchDrag } from "./fixtures/touch-drag";
import { BOX, mockView } from "./fixtures/convview-phone";
import { enterReadMode } from "./fixtures/phone-more";
import { PHONE_CONVERSATION, READER_CLOSE, openPhoneReader } from "./fixtures/reader";

// CVPHONE - the Conversation view on the phone (390x844, touch): the title bar's Conversation icon
// opens it over the upper part of the watch box (a drag of any length is the terminal's own history
// and never opens it); the strip, the prompt box and the Drive dock stay usable; it closes by its
// Close button, the same icon, Back and Read mode, and by nothing else (not a drag at either end,
// not a send). The daemon's `/view` read is mocked with SYNTHETIC turns; the xterm, the phone
// scroller, the sheet and the geometry are real. CHROMIUM only (the real Android Back is the
// operator's by-hand check).

interface Stats {
  inputs: string[];
}

const VP = "[data-kb-term-viewport]";
const CONV = ".kb-term-phone__conv";
const WATCH = ".kb-term-phone__watch";
const SCROLL = '[data-testid="convview-scroll"]';

async function openPhone(page: Page): Promise<Stats> {
  await installCloseWatcherStub(page);
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness: "claude",
    tailText: BOX,
    drive: true,
    viewer: "ws-e2eviewer01",
  })) as Stats;
  await mockView(page, 24);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(".kb-drive")).toBeVisible();
  return stats;
}

/** The phone scroller's drag on the terminal: down = the history scrolls up. */
async function dragTerminal(page: Page, px = 300): Promise<void> {
  const w = (await page.locator(WATCH).boundingBox())!;
  await touchDrag(page, Math.round(w.x + 40), Math.round(w.y + 20), Math.round(w.y + 20 + px));
}

async function viewport(page: Page): Promise<{ vy: number; base: number }> {
  const vp = page.locator(VP);
  return { vy: Number(await vp.getAttribute("data-kb-term-vy")), base: Number(await vp.getAttribute("data-kb-term-base")) };
}

async function liveWatchers(page: Page): Promise<number> {
  return page.evaluate(() => (window as unknown as { __cw: { live: number } }).__cw.live);
}

async function androidBack(page: Page): Promise<void> {
  await page.evaluate(() => {
    const cw = (window as unknown as { __cw: { instances: Array<{ alive: boolean; requestClose(): void }> } }).__cw;
    [...cw.instances].reverse().find((w) => w.alive)?.requestClose();
  });
}

test.describe("CVPHONE phone 390x844", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("a drag down only scrolls the terminal; the icon opens the view over the upper part; the strip, the prompt box and the dock stay clear", async ({ page }) => {
    await openPhone(page);
    await expect(page.locator(CONV)).toHaveCount(0);
    // The slot of a terminal with a conversation is the Conversation icon, not pressed while closed.
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "false");
    await dragTerminal(page);
    await expect.poll(async () => {
      const v = await viewport(page);
      return v.vy < v.base;
    }).toBe(true);
    await page.waitForTimeout(600);
    await expect(page.locator(CONV)).toHaveCount(0);

    await openPhoneReader(page);
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator("[data-kb-convview]")).toBeVisible();
    // The pin leaves the live xterm at the bottom.
    await expect.poll(async () => {
      const v = await viewport(page);
      return v.vy === v.base;
    }).toBe(true);

    const m = await page.evaluate(
      (sel) => {
        const r = (e: Element) => e.getBoundingClientRect();
        const c = document.querySelector(sel.conv)!;
        const watch = document.querySelector(sel.watch)!;
        const screen = document.querySelector(".xterm-screen")!;
        const dock = document.querySelector(".kb-drive")!;
        const wrap = document.querySelector(".kb-term-phone__wrap")!;
        const sr = r(screen);
        const rows = Number(document.querySelector("[data-kb-term-viewport]")!.getAttribute("data-kb-term-rows"));
        const cell = sr.height / rows;
        // The last screen row and the prompt-box row: what the strip must keep reachable.
        const lastRowY = sr.bottom - cell / 2;
        const hit = document.elementFromPoint(sr.left + 20, lastRowY);
        return {
          convTop: r(c).top,
          convBottom: r(c).bottom,
          watchTop: r(watch).top,
          watchBottom: r(watch).bottom,
          screenBottom: sr.bottom,
          cell,
          dockTop: r(dock).top,
          lastRowInsideConv: hit ? c.contains(hit) : false,
          convInWrap: wrap.contains(c),
          touchAction: getComputedStyle(document.querySelector(sel.scroll)!).touchAction,
        };
      },
      { conv: CONV, watch: WATCH, scroll: SCROLL },
    );
    expect(m.convInWrap).toBe(false);
    expect(m.lastRowInsideConv).toBe(false);
    // CVPHONE2: the prompt box (5 rows in this synthetic box) stays under the view, and the view never reaches the dock.
    expect(m.convBottom).toBeLessThanOrEqual(m.screenBottom - 5 * m.cell + 2);
    expect(m.convBottom).toBeLessThanOrEqual(m.dockTop + 1);
    expect(m.convBottom).toBeLessThanOrEqual(m.watchBottom + 1);
    expect(m.convTop).toBeGreaterThanOrEqual(m.watchTop - 1);
    expect(m.touchAction).toBe("pan-y");
  });

  test("a finger drag inside the view scrolls the view, not the page or the live terminal, and a drag past either end closes nothing", async ({ page }) => {
    await openPhone(page);
    await openPhoneReader(page);
    const sc = page.locator(SCROLL);
    const b = (await sc.boundingBox())!;
    const before = await sc.evaluate((e) => e.scrollTop);
    // The list opens at its end: a finger moving DOWN scrolls it back through the history.
    await touchDrag(page, Math.round(b.x + b.width / 2), Math.round(b.y + 20), Math.round(b.y + b.height - 20));
    await expect.poll(() => sc.evaluate((e) => e.scrollTop)).not.toBe(before);
    expect(await page.evaluate(() => (document.scrollingElement as HTMLElement).scrollTop)).toBe(0);
    const v = await viewport(page);
    expect(v.vy).toBe(v.base);

    // At the very end a finger pushing further (up), and at the very top a finger pulling further (down):
    // the list has nowhere to go, the view stays, the page and the live terminal do not move.
    await sc.evaluate((e) => {
      e.scrollTop = e.scrollHeight;
    });
    await touchDrag(page, Math.round(b.x + b.width / 2), Math.round(b.y + b.height - 20), Math.round(b.y + 20));
    await touchDrag(page, Math.round(b.x + b.width / 2), Math.round(b.y + b.height - 20), Math.round(b.y + 20));
    await expect(page.locator(CONV)).toBeVisible();
    await sc.evaluate((e) => {
      e.scrollTop = 0;
    });
    await touchDrag(page, Math.round(b.x + b.width / 2), Math.round(b.y + 20), Math.round(b.y + b.height - 20));
    await touchDrag(page, Math.round(b.x + b.width / 2), Math.round(b.y + 20), Math.round(b.y + b.height - 20));
    await page.waitForTimeout(300);
    await expect(page.locator(CONV)).toBeVisible();
    expect(await page.evaluate(() => (document.scrollingElement as HTMLElement).scrollTop)).toBe(0);
    const end = await viewport(page);
    expect(end.vy).toBe(end.base);
  });

  test("Close closes it, the icon opens it again, and the same icon closes it", async ({ page }) => {
    await openPhone(page);
    await openPhoneReader(page);
    await page.locator(READER_CLOSE).click();
    await expect(page.locator(CONV)).toHaveCount(0);
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "false");
    await openPhoneReader(page);
    await page.locator(PHONE_CONVERSATION).click();
    await expect(page.locator(CONV)).toHaveCount(0);
  });

  test("Android Back closes the view first and the sheet second", async ({ page }) => {
    await openPhone(page);
    const sheetOnly = await liveWatchers(page);
    await openPhoneReader(page);
    expect(await liveWatchers(page)).toBe(sheetOnly + 1);
    await androidBack(page);
    await expect(page.locator(CONV)).toHaveCount(0);
    await expect(page.locator(".kb-term-phone")).toBeVisible();
    expect(await liveWatchers(page)).toBe(sheetOnly);
    // The second Back reaches the sheet's own watcher.
    await androidBack(page);
    await expect.poll(() => liveWatchers(page)).toBe(sheetOnly - 1);
  });

  // CVTYPE: typing keeps the view open (see spa-terminal-convview-type), and so does a SEND.
  test("sending Enter reaches the agent and keeps the view open", async ({ page }) => {
    const stats = await openPhone(page);
    await openPhoneReader(page);
    await page.locator('[data-testid="kb-drive-key-Enter"]').click();
    await expect.poll(() => stats.inputs.length).toBeGreaterThan(0);
    await page.waitForTimeout(400);
    await expect(page.locator(CONV)).toBeVisible();
  });

  test("Read mode is a More row here (the slot is Conversation) and going to it closes the view", async ({ page }) => {
    await openPhone(page);
    await expect(page.locator('[data-testid="kb-term-phone-mode"]')).toHaveCount(0);
    await openPhoneReader(page);
    await enterReadMode(page);
    await expect(page.locator(CONV)).toHaveCount(0);
    await expect(page.locator('[data-testid="kb-term-read"]')).toBeVisible();
  });

  test("the soft keyboard shrinking the viewport re-clamps the view: no overlap with the dock; with no room it gives way without closing", async ({ page }) => {
    await openPhone(page);
    await openPhoneReader(page);
    await page.setViewportSize({ width: 390, height: 420 });
    await page.evaluate(() => window.visualViewport?.dispatchEvent(new Event("resize")));
    await expect
      .poll(async () => {
        // Out of sight (not even its bar fits) is one honest outcome; a drawn box must clear the dock.
        if (!(await page.locator(CONV).isVisible())) return true;
        const c = (await page.locator(CONV).boundingBox())!;
        const d = (await page.locator(".kb-drive").boundingBox())!;
        const w = (await page.locator(WATCH).boundingBox())!;
        return c.y + c.height <= d.y + 1 && c.height <= w.height + 1;
      })
      .toBe(true);
    // It did not close: its icon stays pressed, and the room coming back brings the view back.
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
    await page.setViewportSize({ width: 390, height: 844 });
    await page.evaluate(() => window.visualViewport?.dispatchEvent(new Event("resize")));
    await expect(page.locator(CONV)).toBeVisible({ timeout: 8_000 });
  });
});
