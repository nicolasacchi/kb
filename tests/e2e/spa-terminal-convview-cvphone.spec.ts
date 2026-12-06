import { test, expect, type Page } from "@playwright/test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { touchDrag } from "./fixtures/touch-drag";

// CVPHONE - the Conversation view on the phone (390x844, touch): a one-finger drag down the
// terminal opens it over the upper part of the watch box; the strip, the prompt box and the Drive
// dock stay usable; four close paths bring the live terminal back. The daemon's `/view` read is
// mocked with SYNTHETIC turns; the xterm, the phone scroller, the sheet and the geometry are real.
// CHROMIUM only (the real Android Back is the operator's by-hand check).

interface Stats {
  inputs: string[];
}

const VP = "[data-kb-term-viewport]";
const CONV = ".kb-term-phone__conv";
const WATCH = ".kb-term-phone__watch";
const SCROLL = '[data-testid="convview-scroll"]';

const BOX = [
  "\r\n",
  "─".repeat(100),
  "\r\n> \r\n",
  "─".repeat(100),
  "\r\n  status line\r\n  mode line",
  "\u001b[3A\u001b[3G",
].join("");

function turn(ordinal: number): unknown {
  const human = ordinal % 2 === 0;
  return {
    id: `t-${String(ordinal).padStart(12, "0")}`,
    ordinal,
    role: human ? "human" : "assistant",
    ts: null,
    sidechain: false,
    agent_id: null,
    items: [{ item: "Prose", text: human ? `synthetic operator prompt number ${ordinal}` : `synthetic answer ${ordinal}. ${"filler text for height ".repeat(14)}` }],
    raw_lines: [ordinal],
  };
}

async function mockView(page: Page, total: number): Promise<void> {
  const turns = Array.from({ length: total }, (_, i) => turn(i));
  const gen = `${Math.floor(Date.now() / 1000) - 30}-${total}`;
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    const u = new URL(route.request().url());
    const fields = (u.searchParams.get("fields") ?? "").split(",");
    const spec = u.searchParams.get("turns") ?? "40";
    let picked = turns as Array<{ ordinal: number }>;
    if (/^\d+$/.test(spec)) picked = picked.slice(Math.max(0, picked.length - Number(spec)));
    else if (spec.includes("..")) {
      const [a, b] = spec.split("..").map(Number);
      picked = picked.filter((t) => t.ordinal >= a && t.ordinal <= b);
    }
    const body: Record<string, unknown> = {
      grammar: "session-view/1",
      session_id: SID,
      kb: "mem",
      artifact_id: "synthetic",
      turns_total: turns.length,
      turns_returned: picked.length,
    };
    if (fields.includes("turns")) body.turns = picked;
    if (fields.includes("conversation")) {
      body.conversation = {
        schema: "conversation/1",
        total: 0,
        from: null,
        next_cursor: null,
        capture_gen: gen,
        unchanged: u.searchParams.get("conv_gen") === gen,
        rows: [],
      };
    }
    await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-convview.html" }),
    }),
  );
}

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

  test("a drag down opens the view over the upper part; the strip, the prompt box and the dock stay clear", async ({ page }) => {
    await openPhone(page);
    await expect(page.locator(CONV)).toHaveCount(0);
    await dragTerminal(page);
    const conv = page.locator(CONV);
    await expect(conv).toBeVisible();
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
    // At least the six-row minimum strip stays under the view, and the view never reaches the dock.
    expect(m.convBottom).toBeLessThanOrEqual(m.screenBottom - 6 * m.cell + 2);
    expect(m.convBottom).toBeLessThanOrEqual(m.dockTop + 1);
    expect(m.convBottom).toBeLessThanOrEqual(m.watchBottom + 1);
    expect(m.convTop).toBeGreaterThanOrEqual(m.watchTop - 1);
    expect(m.touchAction).toBe("pan-y");
  });

  test("a finger drag inside the view scrolls the view, not the page or the live terminal", async ({ page }) => {
    await openPhone(page);
    await dragTerminal(page);
    await expect(page.locator(CONV)).toBeVisible();
    const sc = page.locator(SCROLL);
    const b = (await sc.boundingBox())!;
    const before = await sc.evaluate((e) => e.scrollTop);
    // The list opens at its end: a finger moving DOWN scrolls it back through the history.
    await touchDrag(page, Math.round(b.x + b.width / 2), Math.round(b.y + 20), Math.round(b.y + b.height - 20));
    await expect.poll(() => sc.evaluate((e) => e.scrollTop)).not.toBe(before);
    expect(await page.evaluate(() => (document.scrollingElement as HTMLElement).scrollTop)).toBe(0);
    const v = await viewport(page);
    expect(v.vy).toBe(v.base);
  });

  test("Back to live closes it and a later drag opens it again", async ({ page }) => {
    await openPhone(page);
    await dragTerminal(page);
    await expect(page.locator(CONV)).toBeVisible();
    await page.locator('[data-testid="convview-back"]').click();
    await expect(page.locator(CONV)).toHaveCount(0);
    await dragTerminal(page);
    await expect(page.locator(CONV)).toBeVisible();
  });

  test("Android Back closes the view first and the sheet second", async ({ page }) => {
    await openPhone(page);
    const sheetOnly = await liveWatchers(page);
    await dragTerminal(page);
    await expect(page.locator(CONV)).toBeVisible();
    expect(await liveWatchers(page)).toBe(sheetOnly + 1);
    await androidBack(page);
    await expect(page.locator(CONV)).toHaveCount(0);
    await expect(page.locator(".kb-term-phone")).toBeVisible();
    expect(await liveWatchers(page)).toBe(sheetOnly);
    // The second Back reaches the sheet's own watcher.
    await androidBack(page);
    await expect.poll(() => liveWatchers(page)).toBe(sheetOnly - 1);
  });

  // CVTYPE: typing keeps the view open (a Tab does not close it, see spa-terminal-convview-type); a SEND closes it.
  test("sending Enter closes the view", async ({ page }) => {
    const stats = await openPhone(page);
    await dragTerminal(page);
    await expect(page.locator(CONV)).toBeVisible();
    await page.locator('[data-testid="kb-drive-key-Enter"]').click();
    await expect(page.locator(CONV)).toHaveCount(0);
    await expect.poll(() => stats.inputs.length).toBeGreaterThan(0);
  });

  test("Read mode closes the view", async ({ page }) => {
    await openPhone(page);
    await dragTerminal(page);
    await expect(page.locator(CONV)).toBeVisible();
    await page.locator('[data-testid="kb-term-phone-mode"]').click();
    await expect(page.locator(CONV)).toHaveCount(0);
    await expect(page.locator('[data-testid="kb-term-read"]')).toBeVisible();
  });

  test("the soft keyboard shrinking the viewport re-clamps the view: no overlap with the dock, or it closes", async ({ page }) => {
    await openPhone(page);
    await dragTerminal(page);
    await expect(page.locator(CONV)).toBeVisible();
    await page.setViewportSize({ width: 390, height: 420 });
    await page.evaluate(() => window.visualViewport?.dispatchEvent(new Event("resize")));
    await expect
      .poll(async () => {
        if ((await page.locator(CONV).count()) === 0) return true;
        const c = (await page.locator(CONV).boundingBox())!;
        const d = (await page.locator(".kb-drive").boundingBox())!;
        const w = (await page.locator(WATCH).boundingBox())!;
        return c.y + c.height <= d.y + 1 && c.height <= w.height + 1;
      })
      .toBe(true);
  });
});
