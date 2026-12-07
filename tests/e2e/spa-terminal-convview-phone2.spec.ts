import { test, expect, type Page } from "@playwright/test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { touchDrag } from "./fixtures/touch-drag";
import { BOX, mockView } from "./fixtures/convview-phone";

// CVPHONE2 - the phone Conversation view, round 2 (390x844, touch, CHROMIUM): it opens reliably (a slow
// or failed first read, output streaming while the finger drags), it spans the watch from its top down to
// the prompt box, and it works with the soft keyboard up (modelled with CDP `Emulation.setDeviceMetricsOverride`
// keeping the screen size: `page.setViewportSize` alone is not a keyboard). The `/view` read is mocked with
// SYNTHETIC turns; the xterm, the phone scroller, the sheet and every geometry are real. Real Android is the
// operator's by-hand pass (listed in the PR).

const VP = "[data-kb-term-viewport]";
const CONV = ".kb-term-phone__conv";
const WATCH = ".kb-term-phone__watch";
const SCROLL = '[data-testid="convview-scroll"]';
const PROXY = "[data-kb-term-input]";
/** The synthetic prompt box (BOX): rule, typed line, rule, two status rows. */
const BOX_ROWS = 5;
/** A keyboard of about 300 px on the 844 px phone. */
const KB_VV = 544;

/** One redraw while "Claude works": a new output line above the box, then the box again. */
function redraw(k: number): string {
  return [
    "\u001b[1A\r\u001b[J",
    `streamed output line ${k}\r\n`,
    "─".repeat(100),
    "\r\n> \r\n",
    "─".repeat(100),
    "\r\n  status line\r\n  mode line",
    "\u001b[3A\u001b[3G",
  ].join("");
}

interface Stats {
  inputs: string[];
  release(): void;
}

async function openPhone(page: Page, o: { streaming?: boolean; before?: () => Promise<void> } = {}): Promise<Stats> {
  await installCloseWatcherStub(page);
  const numbered = 300 * 8; // "L000001\r\n" per line
  const tail = o.streaming ? BOX + Array.from({ length: 60 }, (_, k) => redraw(k)).join("") : BOX;
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness: "claude",
    tailText: tail,
    drive: true,
    viewer: "ws-e2eviewer01",
    ...(o.streaming ? { holdAt: numbered + Buffer.byteLength(BOX, "utf8"), pace: 80 } : {}),
  })) as Stats;
  await mockView(page, 24);
  await o.before?.();
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(".kb-drive")).toBeVisible();
  return stats;
}

/** Only the conversation read (`fields=conversation`), not the turns the open view loads. */
const isConversationRead = (url: string): boolean => new URL(url).searchParams.get("fields") === "conversation";

async function dragTerminal(page: Page, px = 300, dy = 20): Promise<void> {
  const w = (await page.locator(WATCH).boundingBox())!;
  await touchDrag(page, Math.round(w.x + 40), Math.round(w.y + dy), Math.round(w.y + dy + px));
}

async function viewport(page: Page): Promise<{ vy: number; base: number }> {
  const vp = page.locator(VP);
  return { vy: Number(await vp.getAttribute("data-kb-term-vy")), base: Number(await vp.getAttribute("data-kb-term-base")) };
}

async function keyboard(page: Page, height: number): Promise<void> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setDeviceMetricsOverride", {
    width: 390,
    height,
    deviceScaleFactor: 1,
    mobile: true,
    screenWidth: 390,
    screenHeight: 844,
  });
  await expect.poll(() => page.evaluate(() => Math.round(window.visualViewport?.height ?? 0))).toBe(height);
}

/** The focus owner (and the tapped element) at a step, printed to the CI log. */
async function diag(page: Page, label: string, at?: [number, number]): Promise<void> {
  const d = await page.evaluate((pt) => {
    const a = document.activeElement;
    const hit = pt ? document.elementFromPoint(pt[0], pt[1]) : null;
    return {
      active: a ? `${a.tagName}${a.hasAttribute("data-kb-term-input") ? "[proxy]" : ""}` : null,
      hit: hit ? `${hit.tagName}.${String((hit as HTMLElement).className).slice(0, 40)}` : null,
      vv: Math.round(window.visualViewport?.height ?? 0),
    };
  }, at ?? null);
  console.log(`CVPHONE2-DIAG ${label} ${JSON.stringify(d)}`);
}

async function geometry(page: Page): Promise<{
  watchTop: number;
  watchH: number;
  convTop: number;
  convH: number;
  screenBottom: number;
  cell: number;
  compact: boolean;
  scrollH: number;
  scrollScrollH: number;
  lineH: number;
}> {
  return page.evaluate(
    (sel) => {
      const r = (s: string): DOMRect => document.querySelector(s)!.getBoundingClientRect();
      const rows = Number(document.querySelector(sel.vp)!.getAttribute("data-kb-term-rows"));
      const screen = r(".xterm-screen");
      const scroll = document.querySelector(sel.scroll) as HTMLElement;
      const font = parseFloat(getComputedStyle(scroll).fontSize);
      return {
        watchTop: r(sel.watch).top,
        watchH: r(sel.watch).height,
        convTop: r(sel.conv).top,
        convH: r(sel.conv).height,
        screenBottom: screen.bottom,
        cell: screen.height / rows,
        compact: document.querySelector("[data-kb-convview]")!.hasAttribute("data-compact"),
        scrollH: scroll.clientHeight,
        scrollScrollH: scroll.scrollHeight,
        lineH: font * 1.5,
      };
    },
    { vp: VP, conv: CONV, watch: WATCH, scroll: SCROLL },
  );
}

test.describe("CVPHONE2 phone 390x844", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("a cold first drag with the conversation read delayed 4 s opens with no second drag", async ({ page }) => {
    let requested = 0;
    let answered = 0;
    const stats = await openPhone(page, {
      before: async () => {
        // Registered after mockView: it runs first, waits, then hands the request on to the mock.
        await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
          if (isConversationRead(route.request().url()) && requested === 0) {
            requested = Date.now();
            await new Promise((r) => setTimeout(r, 4000));
            answered = Date.now();
          }
          await route.fallback();
        });
      },
    });
    void stats;
    await dragTerminal(page);
    // The finger lifted before the answer: raw scrolling so far.
    expect(answered).toBe(0);
    await expect(page.locator(CONV)).toBeVisible({ timeout: 12_000 });
    expect(requested).toBeGreaterThan(0);
    expect(answered).toBeGreaterThan(0);
    const v = await viewport(page);
    expect(v.vy).toBe(v.base);
  });

  test("a read that fails (after its own retry) is read again by the next gesture and the view opens", async ({ page }) => {
    let failures = 0;
    let reads = 0;
    await openPhone(page, {
      before: async () => {
        await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
          if (isConversationRead(route.request().url())) {
            reads += 1;
            // The query retries once by itself: two failures leave it in the error state.
            if (failures < 2) {
              failures += 1;
              await route.fulfill({ status: 500, contentType: "application/json", body: "{}" });
              return;
            }
          }
          await route.fallback();
        });
      },
    });
    await expect.poll(() => failures).toBe(2);
    await page.waitForTimeout(500);
    await expect(page.locator(CONV)).toHaveCount(0);
    await dragTerminal(page);
    if ((await page.locator(CONV).count()) === 0) await dragTerminal(page, 300, 40);
    await expect(page.locator(CONV)).toBeVisible({ timeout: 8_000 });
    expect(reads).toBeGreaterThanOrEqual(3);
  });

  test("output streaming during and right after the drag still opens the view", async ({ page }) => {
    const stats = await openPhone(page, { streaming: true });
    // The box is on screen and the stream is held right after it: the answer streams from here on.
    await page.waitForTimeout(600);
    const before = await viewport(page);
    stats.release();
    await dragTerminal(page);
    await expect(page.locator(CONV)).toBeVisible({ timeout: 12_000 });
    // Output really arrived while the operator was reading.
    await expect.poll(async () => (await viewport(page)).base).toBeGreaterThan(before.base);
    await expect.poll(async () => {
      const v = await viewport(page);
      return v.vy === v.base;
    }).toBe(true);
  });

  test("the view runs from the watch top down to the prompt box, keyboard down and up", async ({ page }) => {
    await openPhone(page);
    await dragTerminal(page);
    await expect(page.locator(CONV)).toBeVisible();
    const down = await geometry(page);
    test.info().annotations.push({ type: "geometry-keyboard-down", description: JSON.stringify(down) });
    expect(Math.abs(down.convTop - down.watchTop)).toBeLessThanOrEqual(1);
    expect(Math.abs(down.convTop + down.convH - (down.screenBottom - BOX_ROWS * down.cell))).toBeLessThanOrEqual(2);
    expect(down.compact).toBe(false);

    await page.locator(PROXY).focus();
    await keyboard(page, KB_VV);
    await page.waitForTimeout(600);
    await expect(page.locator(CONV)).toBeVisible();
    const up = await geometry(page);
    test.info().annotations.push({ type: "geometry-keyboard-up", description: JSON.stringify(up) });
    expect(Math.abs(up.convTop - up.watchTop)).toBeLessThanOrEqual(1);
    expect(Math.abs(up.convTop + up.convH - (up.screenBottom - BOX_ROWS * up.cell))).toBeLessThanOrEqual(2);
  });

  test("with the soft keyboard up (about 300 px) the view opens, its list scrolls, and a tap on text keeps the keyboard", async ({ page }) => {
    await openPhone(page);
    // Warm read has landed by now; raise the keyboard first, then drag.
    await page.waitForTimeout(800);
    await page.locator(PROXY).focus();
    await keyboard(page, KB_VV);
    await page.waitForTimeout(500);
    await dragTerminal(page, 300, 5);
    await expect(page.locator(CONV)).toBeVisible({ timeout: 8_000 });
    await diag(page, "opened");
    const g = await geometry(page);
    test.info().annotations.push({ type: "geometry-keyboard-open", description: JSON.stringify(g) });
    // A short view is the compact one: it keeps at least two list lines and the list really scrolls.
    expect(g.compact).toBe(g.convH < 200);
    expect(g.scrollH).toBeGreaterThanOrEqual(2 * g.lineH);
    expect(g.scrollScrollH).toBeGreaterThan(g.scrollH);
    const sc = page.locator(SCROLL);
    const b = (await sc.boundingBox())!;
    const before = await sc.evaluate((e) => e.scrollTop);
    await touchDrag(page, Math.round(b.x + b.width / 2), Math.round(b.y + 10), Math.round(b.y + b.height - 10));
    await expect.poll(() => sc.evaluate((e) => e.scrollTop)).not.toBe(before);
    await diag(page, "after-list-drag");

    // A tap on plain text leaves focus on the typing proxy (the keyboard stays up). Tap a turn that is
    // inside the visible part of the list.
    const pt = await page.evaluate((sel) => {
      const list = document.querySelector(sel.scroll)!.getBoundingClientRect();
      const turns = [...document.querySelectorAll('[data-testid="convview-turn"]')].map((e) => e.getBoundingClientRect());
      const t = turns.find((r) => r.top >= list.top && r.bottom <= list.bottom) ?? turns.find((r) => r.bottom > list.top + 10 && r.top < list.bottom - 10)!;
      const y = Math.max(t.top, list.top) + Math.min(Math.min(t.bottom, list.bottom) - Math.max(t.top, list.top), 40) / 2;
      return [Math.round(list.left + 30), Math.round(y)] as [number, number];
    }, { scroll: SCROLL });
    await page.touchscreen.tap(pt[0], pt[1]);
    await page.waitForTimeout(300);
    await diag(page, "after-tap", pt);
    expect(await page.evaluate(() => document.activeElement?.hasAttribute("data-kb-term-input"))).toBe(true);
    await expect(page.locator(CONV)).toBeVisible();
  });
});
