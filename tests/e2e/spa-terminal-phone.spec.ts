import { test, expect, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, SID } from "./fixtures/fake-tap.mjs";
import { fixtureCard, TERM_ID } from "./fixtures/fake-tap.mjs";
import { MORE_ROW, closeMore, enterReadMode, openMore, tapMoreRow } from "./fixtures/phone-more";
import { GfxFake, placeholderRows, quadPng } from "./spa-terminal-gfx-lib";
import { SETTLE, boxesOf } from "./fixtures/boxes";

// PHIN3: phone direct typing is on by default. This suite's subject is the composer / REST key
// path (and its pixel goldens), so it starts from the stored opt-out; a later init script that
// seeds the pref on (PHIN0 and friends) still wins because it runs after this one.
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "0"));
});

// T17 — the phone terminal view. Runs ONLY on the three phone projects
// (chromium-pixel7, chromium-iphone15, webkit-iphone15; see
// playwright.config.ts). Transport is T14's `fixtures/fake-tap.mjs`; every
// byte is the synthetic numbered-line stream `L000001..LNNNNNN`.
// Gestures are synthetic PointerEvents dispatched on the Watch viewport
// (`pointerType: "touch"`); every assertion goes through the stable
// `data-kb-term-*` attributes, never a window global.

// The fake relay's recorder plus the T17 controls (fixtures/fake-tap.mjs).
type Stats = {
  tickets: number;
  sockets: number;
  froms: (number | null)[];
  inputs: string[];
  closes: number[];
  dropNow(code?: number): void;
  refuse(status: number | null): void;
  release(): void;
};

const VP = "[data-kb-term-viewport]";
const LINE = (i: number) => `L${String(i).padStart(6, "0")}`;
// "L000001\r\n": the stream offset after N lines. (The fake's SEED is sliced at
// 8 bytes per line, so seed sizes below are in its own unit.)
const LINE_BYTES = 9;

async function num(page: Page, name: string): Promise<number> {
  const v = await page.locator(VP).getAttribute(`data-kb-term-${name}`);
  return Number(v);
}

async function openPhone(page: Page, opts: Record<string, unknown>): Promise<Stats> {
  const stats = (await installFakeTerminal(page, opts)) as Stats;
  await page.goto(`${BASE}/sessions/${SID}`);
  await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 15_000 });
  await page.locator('[data-testid="continue-in-terminal"]').click();
  await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  // The seed is applied before it is parsed: wait for the buffer to stop growing
  // so a test never measures a position that is still moving under it. The
  // viewport position is part of the signature: on WebKit CI the bottom position
  // was seen to move by one line (1961 -> 1960) after a test had taken its
  // baseline `vy`, with a sub-lock-distance touch as the only gesture in between.
  let last = "";
  let since = Date.now();
  for (let i = 0; i < 200; i += 1) {
    await page.waitForTimeout(50);
    const len = `${await num(page, "len")}/${await num(page, "vy")}/${await num(page, "base")}`;
    if (len !== last) {
      last = len;
      since = Date.now();
    } else if (Date.now() - since >= 400) break;
  }
  return stats;
}

/** Pixel height of one terminal row, measured from the rendered screen. */
async function cellHeight(page: Page): Promise<number> {
  return page.evaluate(() => {
    const screen = document.querySelector(".xterm-screen") as HTMLElement;
    const rows = Number(document.querySelector("[data-kb-term-viewport]")!.getAttribute("data-kb-term-rows"));
    return screen.getBoundingClientRect().height / rows;
  });
}

type Drag = { x0: number; y0: number; x1: number; y1: number; steps?: number; stepMs?: number; holdMs?: number; wobble?: number };

/** A drag with a finger. Its id is not 1: that is the mouse, which still stands where the test clicked
 * last, and WebKit sends its place again when the layout moves. Ends once the page has written the
 * new position (it does so once per frame). */
async function drag(page: Page, d: Drag): Promise<void> {
  await page.evaluate(async (a) => {
    const vp = document.querySelector("[data-kb-term-viewport]") as HTMLElement;
    const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
    const fire = (type: string, x: number, y: number) =>
      vp.dispatchEvent(
        new PointerEvent(type, {
          pointerId: 11,
          pointerType: "touch",
          isPrimary: true,
          bubbles: true,
          cancelable: true,
          clientX: x,
          clientY: y,
          buttons: type === "pointerup" ? 0 : 1,
        }),
      );
    const steps = a.steps ?? 10;
    const stepMs = a.stepMs ?? 10;
    fire("pointerdown", a.x0, a.y0);
    for (let i = 1; i <= steps; i += 1) {
      await sleep(stepMs);
      const wob = a.wobble ? (i % 2 === 0 ? a.wobble : -a.wobble) : 0;
      fire("pointermove", a.x0 + ((a.x1 - a.x0) * i) / steps + wob, a.y0 + ((a.y1 - a.y0) * i) / steps);
    }
    if (a.holdMs) await sleep(a.holdMs);
    fire("pointerup", a.x1, a.y1);
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  }, d);
}

async function pinch(page: Page, d0: number, d1: number): Promise<void> {
  await page.evaluate(
    async ({ d0, d1 }) => {
      const vp = document.querySelector("[data-kb-term-viewport]") as HTMLElement;
      const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
      const fire = (type: string, id: number, x: number, y: number) =>
        vp.dispatchEvent(
          new PointerEvent(type, {
            pointerId: 10 + id,
            pointerType: "touch",
            isPrimary: id === 1,
            bubbles: true,
            cancelable: true,
            clientX: x,
            clientY: y,
            buttons: type === "pointerup" ? 0 : 1,
          }),
        );
      const cx = 190;
      const cy = 300;
      fire("pointerdown", 1, cx - d0 / 2, cy);
      fire("pointerdown", 2, cx + d0 / 2, cy);
      for (let i = 1; i <= 10; i += 1) {
        await sleep(12);
        const d = d0 + ((d1 - d0) * i) / 10;
        fire("pointermove", 1, cx - d / 2, cy);
        fire("pointermove", 2, cx + d / 2, cy);
      }
      fire("pointerup", 1, cx - d1 / 2, cy);
      fire("pointerup", 2, cx + d1 / 2, cy);
    },
    { d0, d1 },
  );
}

/** Wait until the buffer position has been quiet for `quietMs`. */
async function settled(page: Page, quietMs = 300): Promise<number> {
  let last = await num(page, "vy");
  let since = Date.now();
  for (let i = 0; i < 100; i += 1) {
    await page.waitForTimeout(50);
    const y = await num(page, "vy");
    if (y !== last) {
      last = y;
      since = Date.now();
    } else if (Date.now() - since >= quietMs) break;
  }
  return last;
}

async function readText(page: Page): Promise<string> {
  await enterReadMode(page);
  const el = page.locator('[data-testid="kb-term-read-text"]');
  await expect(el).toBeVisible();
  const t = (await el.textContent()) ?? "";
  await page.locator('[data-testid="kb-term-read-watch"]').click();
  return t;
}

test.describe("T17 phone terminal: layout and gestures @phone", () => {
  test("layout: opens in a Sheet at the real 120-column grid, pannable; widths attached", async ({ page }, info) => {
    await openPhone(page, { total: 2000, seedLines: 2000 });
    await expect(page.locator("[data-kb-sheet]")).toBeVisible();
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-font", "12");
    expect(await num(page, "cols")).toBe(120);
    const m = await page.evaluate(() => {
      const vp = document.querySelector("[data-kb-term-viewport]") as HTMLElement;
      const wrap = vp.parentElement as HTMLElement;
      const screen = document.querySelector(".xterm-screen") as HTMLElement;
      const cellW = screen.getBoundingClientRect().width / 120;
      return {
        innerWidth: window.innerWidth,
        clientWidth: wrap.clientWidth,
        scrollWidth: wrap.scrollWidth,
        cellW,
        visibleCols: Math.floor(wrap.clientWidth / cellW),
      };
    });
    expect(m.scrollWidth).toBeGreaterThan(m.clientWidth);
    await info.attach("phone-widths", { body: JSON.stringify(m, null, 2), contentType: "application/json" });
    await info.attach("phone-12px", { body: await page.screenshot(), contentType: "image/png" });
  });

  test("vertical drag of 10 lines scrolls 10 lines; a fling coasts on momentum without panning", async ({ page }) => {
    // Raw scrolling is what this pins: a harness without the Conversation view, so a scroll up never opens it.
    await openPhone(page, { total: 3000, seedLines: 3000, harness: "codex" });
    const cellH = await cellHeight(page);
    const start = await num(page, "vy");
    expect(start).toBe(await num(page, "base"));
    await drag(page, { x0: 200, y0: 100, x1: 200, y1: 100 + 10 * cellH, holdMs: 200 });
    const afterDrag = await settled(page);
    expect(Math.abs(start - afterDrag - 10)).toBeLessThanOrEqual(1);

    // Fling: 240 px in about 100 ms, released while still moving.
    const before = await num(page, "vy");
    await drag(page, { x0: 200, y0: 100, x1: 200, y1: 340, steps: 10, stepMs: 10 });
    const justAfter = await num(page, "vy");
    await expect.poll(() => num(page, "vy"), { timeout: 5_000 }).not.toBe(justAfter);
    const end = await settled(page, 400);
    const scrolled = before - end;
    expect(scrolled).toBeGreaterThan(Math.floor(240 / cellH));
    expect(await num(page, "sl")).toBe(0);
  });

  test("horizontal drag pans; a 4 px touch locks nothing; a wobble never pans", async ({ page }) => {
    // Raw scrolling is what this pins: a harness without the Conversation view, so a scroll up never opens it.
    await openPhone(page, { total: 2000, seedLines: 2000, harness: "codex" });
    const vy = await num(page, "vy");
    await drag(page, { x0: 300, y0: 200, x1: 100, y1: 200 });
    expect(await num(page, "sl")).toBeGreaterThan(100);
    expect(await num(page, "vy")).toBe(vy);

    const sl = await num(page, "sl");
    await drag(page, { x0: 200, y0: 200, x1: 204, y1: 203, steps: 3 });
    expect(await num(page, "sl")).toBe(sl);
    expect(await num(page, "vy")).toBe(vy);

    // Back to the left edge, then a vertical drag with a 6 px cross-axis wobble.
    await page.evaluate(() => {
      (document.querySelector("[data-kb-term-viewport]")!.parentElement as HTMLElement).scrollLeft = 0;
    });
    await expect.poll(() => num(page, "sl")).toBe(0);
    const cellH = await cellHeight(page);
    await drag(page, { x0: 200, y0: 100, x1: 200, y1: 100 + 10 * cellH, wobble: 6, holdMs: 200 });
    await settled(page);
    expect(await num(page, "sl")).toBe(0);
    expect(await num(page, "vy")).toBeLessThan(vy);
  });

  test("pinch snaps to discrete font steps, never changes the grid, persists, and uses no transform", async ({
    page,
  }) => {
    await openPhone(page, { total: 1000, seedLines: 1000 });
    const rows = await num(page, "rows");
    await pinch(page, 100, 160);
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-font", "20");
    await pinch(page, 200, 60);
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-font", "8");
    expect(await num(page, "cols")).toBe(120);
    expect(await num(page, "rows")).toBe(rows);
    const bad = await page.evaluate(() => {
      const found: string[] = [];
      const host = document.querySelector(".xterm") as HTMLElement;
      for (let el: HTMLElement | null = host; el && el !== document.documentElement; el = el.parentElement) {
        const t = getComputedStyle(el).transform;
        if (t && t !== "none") found.push(`ancestor:${el.className || el.tagName}`);
      }
      for (const el of host.querySelectorAll<HTMLElement>("*")) {
        if (el.closest(".scrollbar")) continue;
        const t = getComputedStyle(el).transform;
        if (t && t !== "none") found.push(`inner:${el.className || el.tagName}`);
      }
      return found;
    });
    expect(bad).toEqual([]);
    // xterm's own scrollbar is not drawn on the phone: it would lie over the last columns, and the page's scroller owns every gesture.
    expect(
      await page.evaluate(() =>
        [...document.querySelectorAll<HTMLElement>("[data-kb-term-viewport] .xterm-scrollable-element > .scrollbar")].filter((b) => b.getBoundingClientRect().width > 0).length,
      ),
    ).toBe(0);
    expect(await page.evaluate(() => localStorage.getItem("kb-term-phone-font"))).toBe("8");
    // The persisted step survives a reload.
    // /term/:id reopens the panel by itself after a reload.
    await page.reload();
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-font", "8", { timeout: 30_000 });
  });

  test("real touch (CDP): a swipe scrolls the buffer and never the page @phone", async ({ page, browserName }) => {
    test.skip(browserName !== "chromium", "CDP Input.dispatchTouchEvent is Chromium-only");
    // Raw scrolling is what this pins: a harness without the Conversation view, so a scroll up never opens it.
    await openPhone(page, { total: 3000, seedLines: 3000, harness: "codex" });
    const cellH = await cellHeight(page);
    const start = await num(page, "vy");
    // The Watch area is bottom-anchored: aim inside the part that is visible.
    const box = (await page.locator(".kb-term-phone__watch").boundingBox())!;
    const x = Math.round(box.x + 40);
    const y0 = Math.round(box.y + 20);
    const cdp = await page.context().newCDPSession(page);
    const touch = (type: string, y?: number) =>
      cdp.send("Input.dispatchTouchEvent", {
        type,
        touchPoints: y === undefined ? [] : [{ x, y }],
      });
    await touch("touchStart", y0);
    for (let i = 1; i <= 12; i += 1) {
      await touch("touchMove", y0 + Math.round(i * cellH));
      await page.waitForTimeout(16);
    }
    await page.waitForTimeout(150);
    await touch("touchEnd");
    const end = await settled(page, 400);
    expect(start - end).toBeGreaterThanOrEqual(8);
    expect(await page.evaluate(() => document.scrollingElement?.scrollTop ?? 0)).toBe(0);
  });
});

test.describe("T17 phone terminal: Read view @phone", () => {
  test("a long press opens Read; a 12 px move first keeps Watch; Watch resumes in place", async ({ page }) => {
    await openPhone(page, { total: 2000, seedLines: 2000 });
    // Scroll up a little so "Watch resumes at the same position" is meaningful.
    const cellH = await cellHeight(page);
    await drag(page, { x0: 200, y0: 100, x1: 200, y1: 100 + 20 * cellH, holdMs: 200 });
    const vy = await settled(page);

    await drag(page, { x0: 200, y0: 300, x1: 200, y1: 312, steps: 4, holdMs: 600 });
    await expect(page.locator('[data-testid="kb-term-read"]')).toHaveCount(0);

    await drag(page, { x0: 200, y0: 300, x1: 200, y1: 300, steps: 1, stepMs: 600 });
    const read = page.locator('[data-testid="kb-term-read-text"]');
    await expect(read).toBeVisible();
    expect(await read.textContent()).toContain(LINE(2000));
    expect(await read.evaluate((el) => getComputedStyle(el).userSelect)).toBe("text");

    await page.locator('[data-testid="kb-term-read-watch"]').click();
    await expect(page.locator(VP)).toBeVisible();
    expect(await num(page, "vy")).toBe(vy);
  });
});

test.describe("T17 phone terminal: reconnect @phone", () => {
  test("resume after four drops: no gap, strictly increasing from, Read text equals the stream", async ({ page }) => {
    const TOTAL = 2000;
    const stats = await openPhone(page, { total: TOTAL, seedLines: 500, drops: 4, dropEvery: 1024, rewind: 37 });
    const len = TOTAL * LINE_BYTES;
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-offset", String(len), { timeout: 60_000 });
    expect(await page.locator(VP).getAttribute("data-kb-term-gaps")).toBe("0");
    expect(await page.locator(VP).getAttribute("data-kb-term-resets")).toBe("1");
    const froms = stats.froms.filter((f) => f !== null) as number[];
    expect(froms.length).toBeGreaterThanOrEqual(4);
    for (let i = 1; i < froms.length; i += 1) expect(froms[i]).toBeGreaterThan(froms[i - 1]);
    // The offset counts bytes handed to xterm; wait for them to be parsed.
    let text = "";
    await expect
      .poll(
        async () => {
          text = await readText(page);
          return text.includes(`${LINE(TOTAL)}\n`);
        },
        { timeout: 30_000 },
      )
      .toBe(true);
    const expected = Array.from({ length: TOTAL }, (_, i) => LINE(i + 1));
    // The Read view hard-breaks at the grid width and right-trims, exactly like
    // the numbered stream (8 columns per line), so the lines are the stream.
    expect(text.replace(/\n$/, "").split("\n")).toEqual(expected);
  });

  test("backoff: a refused network makes few attempts, and `online` bypasses the pending delay", async ({
    page,
    browserName,
  }) => {
    test.skip(browserName !== "chromium", "backoff timing is asserted on Chromium only");
    const stats = await openPhone(page, { total: 1200, seedLines: 400, holdAt: 400 * 8 + 800 });
    const base = stats.tickets;
    stats.refuse(503);
    stats.dropNow();
    await page.waitForTimeout(3000);
    // 250/500/1000/2000 ms backoff: at most about 5 attempts in 3 s (a fixed 100 ms loop made 30).
    expect(stats.tickets - base).toBeLessThanOrEqual(6);
    // Let the delay grow past 4 s, then restore the network.
    await expect.poll(() => stats.tickets - base, { timeout: 30_000 }).toBeGreaterThanOrEqual(5);
    const sockets = stats.sockets;
    stats.refuse(null);
    stats.release();
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await expect.poll(() => stats.sockets, { timeout: 3_000 }).toBeGreaterThan(sockets);
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-offset", String(1200 * LINE_BYTES), { timeout: 10_000 });
  });

  test("a resume while scrolled up leaves the viewport where it was and offers Jump to latest", async ({ page }) => {
    const TOTAL = 3000;
    const hold = 1000 * 8 + 800 * 8;
    // Raw scrolling is what this pins: a harness without the Conversation view, so a scroll up never opens it.
    const stats = await openPhone(page, { total: TOTAL, seedLines: 1000, holdAt: hold, harness: "codex" });
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-offset", String(hold), { timeout: 30_000 });
    const cellH = await cellHeight(page);
    await drag(page, { x0: 200, y0: 100, x1: 200, y1: 100 + 50 * cellH, holdMs: 200 });
    const vy = await settled(page);
    expect(vy).toBeLessThan(await num(page, "base"));
    await expect(page.locator('[data-testid="kb-term-phone-jump"]')).toBeVisible();
    const sockets = stats.sockets;
    stats.dropNow();
    await expect.poll(() => stats.sockets, { timeout: 15_000 }).toBeGreaterThan(sockets);
    stats.release();
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-offset", String(TOTAL * LINE_BYTES), { timeout: 30_000 });
    expect(await num(page, "vy")).toBe(vy);
    expect(await page.locator(VP).getAttribute("data-kb-term-resets")).toBe("1");
    await expect(page.locator('[data-testid="kb-term-phone-jump"]')).toBeVisible();
    await page.locator('[data-testid="kb-term-phone-jump"]').click();
    await expect.poll(async () => (await num(page, "base")) - (await num(page, "vy"))).toBe(0);
  });
});

test.describe("T17 phone terminal: host and lifecycle @phone", () => {
  test("Back closes the sheet through the platform close request, no history entry", async ({ page }) => {
    await installCloseWatcherStub(page);
    await openPhone(page, { total: 500, seedLines: 500 });
    const len = await page.evaluate(() => history.length);
    await page.evaluate(() =>
      (window as unknown as { __cw: { instances: { alive: boolean; requestClose(): void }[] } }).__cw.instances
        .filter((w) => w.alive)
        .at(-1)!
        .requestClose(),
    );
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
    expect(await page.evaluate(() => history.length)).toBe(len);
  });

  test("keyboard-less: a tap never focuses an editable and nothing is sent", async ({ page }) => {
    const stats = await openPhone(page, { total: 500, seedLines: 500 });
    const vis = (await page.locator(".kb-term-phone__watch").boundingBox())!;
    await page.touchscreen.tap(vis.x + 60, vis.y + 60);
    const focus = await page.evaluate(() => {
      const el = document.activeElement as HTMLTextAreaElement | HTMLInputElement | null;
      return {
        tag: el?.tagName ?? "",
        xterm: el?.classList.contains("xterm-helper-textarea") ?? false,
        readOnly: (el as HTMLTextAreaElement | null)?.readOnly ?? false,
        inputMode: (el as HTMLTextAreaElement | null)?.inputMode ?? "",
      };
    });
    if (focus.xterm) {
      expect(focus.readOnly).toBe(true);
      expect(focus.inputMode).toBe("none");
    } else {
      expect(["TEXTAREA", "INPUT"]).not.toContain(focus.tag);
    }
    expect(stats.inputs).toEqual([]);
  });

  test("rotation across the breakpoint keeps one socket and never re-seeds", async ({ page }) => {
    const stats = await openPhone(page, { total: 1500, seedLines: 800, holdAt: 800 * 8 + 400 * 8 });
    const size = page.viewportSize()!;
    await page.setViewportSize({ width: 1000, height: 700 });
    // Desktop view: the same xterm element is re-parented into the desktop host.
    await expect(page.locator("[data-kb-term]")).toBeVisible();
    await expect(page.locator("[data-kb-term] .xterm")).toHaveCount(1);
    await page.setViewportSize(size);
    // Back below the breakpoint the shell is on its phone layout again, and the
    // sheet (portaled) stays visible without anyone reopening it.
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-kb-term-layout", "phone");
    await expect(page.locator("[data-kb-sheet]")).toBeAttached();
    await expect(page.locator(VP)).toBeVisible();
    await expect(page.locator(`${VP} .xterm`)).toHaveCount(1);
    stats.release();
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-offset", String(1500 * LINE_BYTES), { timeout: 30_000 });
    expect(stats.sockets).toBe(1);
    expect(stats.tickets).toBe(1);
    expect(await page.locator(VP).getAttribute("data-kb-term-resets")).toBe("1");
    // The line count is written once per frame, after the offset: wait for it.
    await expect.poll(() => num(page, "len")).toBeGreaterThanOrEqual(1500);
  });
});

// FUTERMFIT — grid ownership from the phone. The web outranks a local attach,
// so "Fit to phone" never asks about a `local:*` owner; "Release grid" shows
// while the web owns the grid; and the page never scrolls sideways. The fake
// relay's Drive controls are on (`drive: true`); the list row's owner is
// `gridOwner`.
type DriveStats = Stats & { drive: Array<{ op: string; json: Record<string, unknown> | null }> };

test.describe("FUTERMFIT phone grid ownership @phone", () => {
  const ops = (s: DriveStats): string[] => s.drive.map((c) => c.op);

  test("Fit to phone with a local-attach owner shows no confirm and says it took the grid", async ({ page }) => {
    const stats = (await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "local:9" })) as DriveStats;
    // PHUI-TERM: Fit to phone and Release grid are rows of the More sheet.
    await openMore(page);
    await expect(page.locator(MORE_ROW.release)).toHaveCount(0);
    await page.locator(MORE_ROW.fit).click();
    await expect.poll(() => ops(stats)).toEqual(["take-size"]);
    await expect(page.locator('[data-testid="kb-drive-caption"]')).toContainText("Took the grid from the local attach");
    // No confirm was ever raised.
    await expect(page.locator(".confirm__go")).toHaveCount(0);
    // The sentence is a passing one, with the composer as with direct typing: it goes after 5 s.
    await expect(page.getByText("Took the grid from the local attach")).toHaveCount(0, { timeout: 9_000 });
  });

  test("Release grid is visible while the web owns the grid, and posts release-size", async ({ page }) => {
    const stats = (await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "kb-term" })) as DriveStats;
    await openMore(page);
    const release = page.locator(MORE_ROW.release);
    await expect(release).toBeVisible();
    await release.click();
    await expect.poll(() => ops(stats)).toEqual(["release-size"]);
    expect(stats.drive[0].json).toEqual({});
    await expect(page.locator('[data-testid="kb-drive-caption"]')).toHaveText("Released the grid.");
  });

  // The fit is kept: back from another app, over the Conversation view and at another text size, every column is whole.
  test("a fitted grid stays whole: text size, another client's grid while the page was away, and a browser that holds the size", async ({ page }) => {
    const stats = (await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: null, followTakes: true })) as DriveStats & {
      resizeGrid(cols: number, rows: number, owner?: string | null): void;
      listRow(patch: Record<string, unknown> | null): void;
    };
    const takes = (): number => ops(stats).filter((o) => o === "take-size").length;
    /** "whole" when the screen lies inside the view and nothing is panned or can be. */
    const edges = (): Promise<string> =>
      page.evaluate(() => {
        const wrap = document.querySelector<HTMLElement>(".kb-term-phone__wrap")!;
        const s = document.querySelector("[data-kb-term-viewport] .xterm-screen")!.getBoundingClientRect();
        const w = wrap.getBoundingClientRect();
        const ok = s.left >= w.left - 0.5 && s.right <= w.right + 0.5 && wrap.scrollLeft === 0 && wrap.scrollWidth <= wrap.clientWidth;
        return ok ? "whole" : `${s.left - w.left}..${w.right - s.right} sl ${wrap.scrollLeft} sw ${wrap.scrollWidth}/${wrap.clientWidth}`;
      });
    const away = (hidden: boolean): Promise<void> =>
      page.evaluate((h) => {
        Object.defineProperty(document, "visibilityState", { configurable: true, get: () => (h ? "hidden" : "visible") });
        Object.defineProperty(document, "hidden", { configurable: true, get: () => h });
        document.dispatchEvent(new Event("visibilitychange"));
      }, hidden);

    await tapMoreRow(page, "fit");
    await expect.poll(() => num(page, "cols")).toBeLessThan(120);
    const fitted = await num(page, "cols");
    await expect.poll(edges).toBe("whole");
    expect(takes()).toBe(1);

    // A larger text takes the grid again for it, once.
    await openMore(page);
    await page.locator(MORE_ROW.fontUp).click();
    await closeMore(page);
    await expect.poll(() => num(page, "cols")).toBeLessThan(fitted);
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-font", "13");
    await expect.poll(edges).toBe("whole");
    expect(takes()).toBe(2);
    const larger = await num(page, "cols");

    // Another client left it wider while another app was in front.
    await away(true);
    stats.resizeGrid(larger + 4, 40, "kb-term");
    await expect.poll(() => num(page, "cols")).toBe(larger + 4);
    await away(false);
    await expect.poll(() => num(page, "cols")).toBe(larger);
    await expect.poll(edges).toBe("whole");
    expect(takes()).toBe(3);

    // A browser that is still there keeps its size: the text gives way, nothing is taken.
    await away(true);
    stats.listRow({ grid_browser: { id: "0123456789abcdef", here: true } });
    stats.resizeGrid(larger + 4, 40, "kb-term");
    await away(false);
    await expect.poll(() => num(page, "font")).toBeLessThan(13);
    await expect.poll(edges).toBe("whole");
    await page.waitForTimeout(1_000);
    expect(await num(page, "cols")).toBe(larger + 4);
    expect(takes()).toBe(3);
  });

  test("fitted over the keyboard, the grid fills the view once the keyboard is down, and keeps its rows when it is back", async ({ page }) => {
    const stats = await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: null, followTakes: true });
    const takes = (): number => ops(stats).filter((o) => o === "take-size").length;
    const full = page.viewportSize()!;
    const half = { width: full.width, height: Math.round(full.height * 0.55) };
    await page.setViewportSize(half);
    await tapMoreRow(page, "fit");
    await expect.poll(() => num(page, "cols")).toBeLessThan(120);
    await expect.poll(takes).toBe(1);
    const [cols, rows] = [await num(page, "cols"), await num(page, "rows")];
    await page.setViewportSize(full);
    await expect.poll(() => num(page, "rows")).toBeGreaterThan(rows * 1.4);
    const whole = await num(page, "rows");
    expect(await num(page, "cols")).toBe(cols);
    expect(takes()).toBe(2);
    await page.setViewportSize(half);
    await page.waitForTimeout(1_000);
    expect(await num(page, "rows")).toBe(whole);
    expect(takes()).toBe(2);
  });

  // FUTERMFULL — the full detent is the whole dynamic viewport, the title lives in the phone
  // bar only, and the full-screen button follows the browser's own feature detect.
  test("FUTERMFULL: the sheet covers the viewport, one visible title, the bar still works, the full-screen button follows the feature detect", async ({ page }) => {
    await openPhone(page, { total: 300, seedLines: 300 });
    const m = await page.evaluate(() => {
      const sheet = document.querySelector("[data-kb-sheet]") as HTMLElement;
      const r = sheet.getBoundingClientRect();
      const h2 = sheet.querySelector(".kb-sheet__title") as HTMLElement;
      const hr = h2.getBoundingClientRect();
      const bar = sheet.querySelector(".kb-term-phone__title") as HTMLElement;
      return {
        top: r.top,
        height: r.height,
        innerHeight: window.innerHeight,
        sheetTitleW: hr.width,
        sheetTitleH: hr.height,
        titles: sheet.querySelectorAll(".kb-term-phone__title").length,
        barTitle: (bar.textContent ?? "").trim(),
        barTitleW: bar.getBoundingClientRect().width,
        secondLine: (sheet.querySelector('[data-testid="kb-term-phone-line"]')?.textContent ?? "").trim(),
        fsAvailable: document.fullscreenEnabled === true && typeof document.documentElement.requestFullscreen === "function",
      };
    });
    expect(Math.abs(m.height - m.innerHeight), `sheet ${m.height} vs viewport ${m.innerHeight}`).toBeLessThanOrEqual(2);
    expect(Math.abs(m.top)).toBeLessThanOrEqual(2);
    expect(m.sheetTitleW).toBeLessThanOrEqual(1);
    expect(m.sheetTitleH).toBeLessThanOrEqual(1);
    // PHUI-TERM: ONE visible title, never empty: the terminal's automatic name when it has one, else its
    // folder, else its harness. Which of them it is depends on what the daemon knows of the session, so the
    // rule is pinned and not the value. The second line says what the title does not: when the title IS the
    // harness, the harness is not said again under it.
    expect(m.titles).toBe(1);
    expect(m.barTitle).not.toBe("");
    expect(m.barTitleW).toBeGreaterThan(8);
    expect(m.secondLine.split(" · "), `title "${m.barTitle}", second line "${m.secondLine}"`).not.toContain(m.barTitle);
    await openMore(page);
    await expect(page.locator(MORE_ROW.fullscreen)).toHaveCount(m.fsAvailable ? 1 : 0);
    await closeMore(page);
    // Read and back (the slot, or the More row where the slot is Conversation), a font step (a More row; the sheet stays open while stepping)
    await enterReadMode(page);
    await expect(page.locator('[data-testid="kb-term-read-text"]')).toBeVisible();
    await page.locator('[data-testid="kb-term-read-watch"]').click();
    const before = await num(page, "font");
    await openMore(page);
    await page.locator(MORE_ROW.fontUp).click();
    await expect.poll(() => num(page, "font")).toBeGreaterThan(before);
    await expect(page.locator('[data-testid="kb-term-more-sheet"]')).toBeVisible();
    await closeMore(page);
  });

  test("the page has no horizontal overflow with the sheet open, and the dock does not overflow its sheet", async ({ page }) => {
    await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "kb-term" });
    const m = await page.evaluate(() => {
      const dock = document.querySelector('[data-testid="kb-drive"]') as HTMLElement;
      return {
        docW: document.documentElement.scrollWidth,
        vw: window.innerWidth,
        dockScroll: dock.scrollWidth,
        dockClient: dock.clientWidth,
      };
    });
    expect(m.docW).toBeLessThanOrEqual(m.vw);
    expect(m.dockScroll).toBeLessThanOrEqual(m.dockClient);
  });
});

// FUTERMPOLISH — the phone sheet reads cleanly: title, grid size, button row, key
// row, crop hint and full screen (PHUI-TERM: the title bar, the More sheet and the key bar).
test.describe("FUTERMPOLISH phone sheet @phone", () => {
  test("W6a: the title bar shows the terminal's name untruncated, and the state caption is a hidden status", async ({ page }) => {
    await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "kb-term" });
    const m = await page.evaluate(() => {
      const t = document.querySelector('[data-testid="kb-term-phone-title"]') as HTMLElement;
      const c = document.querySelector('[data-testid="kb-term-caption"]') as HTMLElement;
      return {
        title: t.textContent,
        titleCut: t.scrollWidth > t.clientWidth + 1,
        caption: c.textContent,
        captionHidden: c.className.includes("kb-term__sr"),
      };
    });
    expect(["synthetic", "omp"]).toContain(m.title);
    expect(m.titleCut).toBe(false);
    expect(m.caption).toBe("live");
    expect(m.captionHidden).toBe(true);
  });

  test("W6b: the More sheet's Fit row names the real grid and whether it is cropped; the grid chip row is gone", async ({ page }) => {
    await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "kb-term" });
    await expect(page.locator('[data-testid="kb-drive-grid-chip"]')).toHaveCount(0);
    await openMore(page);
    await expect(page.locator(MORE_ROW.fit)).toContainText(/120x40, (cropped|free)/);
    await expect(page.locator(MORE_ROW.release)).toBeVisible();
  });

  test("W6c: every button of the title bar is one line, the same 44 px height", async ({ page }) => {
    await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "kb-term" });
    const heights = await page.evaluate(() =>
      [...document.querySelectorAll(".kb-term-phone__bar button")].map((b) => ({
        id: (b as HTMLElement).dataset.testid ?? "",
        h: Math.round(b.getBoundingClientRect().height),
      })),
    );
    // Read, More and Hide panel on the session page (the terminal page adds the switcher).
    expect(heights.length).toBeGreaterThanOrEqual(3);
    for (const x of heights) expect(x.h, `${x.id}: ${JSON.stringify(heights)}`).toBe(44);
  });

  test("W6d: the key row says it scrolls, and its last key is reachable whole", async ({ page }) => {
    await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "kb-term" });
    const keys = page.locator('[data-testid="kb-drive-keys"]');
    const scrolls = await keys.evaluate((el) => el.scrollWidth > el.clientWidth + 1);
    test.skip(!scrolls, "everything fits this phone: the key row has nothing to signal");
    await expect(keys).toHaveAttribute("data-more", "right");
    await keys.evaluate((el) => {
      el.scrollLeft = el.scrollWidth;
    });
    await expect(keys).not.toHaveAttribute("data-more", "right");
    const cut = await page.evaluate(() => {
      const row = document.querySelector('[data-testid="kb-drive-keys"]') as HTMLElement;
      const last = row.lastElementChild as HTMLElement;
      return Math.round(last.getBoundingClientRect().right - row.getBoundingClientRect().right);
    });
    expect(cut).toBeLessThanOrEqual(1);
  });

  test("PHONEKEYS: a swipe that starts on Esc scrolls the key row and sends nothing; a tap sends one key", async ({ page, browserName }) => {
    test.skip(browserName !== "chromium", "CDP Input.dispatchTouchEvent is Chromium-only");
    const stats = (await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "kb-term" })) as unknown as {
      drive: Array<{ op: string }>;
    };
    const keys = page.locator('[data-testid="kb-drive-keys"]');
    const scrolls = await keys.evaluate((el) => el.scrollWidth > el.clientWidth + 1);
    test.skip(!scrolls, "everything fits this phone: there is nothing to swipe");
    const sent = (): number => stats.drive.filter((c) => c.op === "keys").length;
    const esc = page.locator('[data-testid="kb-drive-key-Esc"]');
    const box = (await esc.boundingBox())!;
    const x0 = Math.round(box.x + box.width / 2);
    const y = Math.round(box.y + box.height / 2);
    const cdp = await page.context().newCDPSession(page);
    const touch = (type: string, x?: number) =>
      cdp.send("Input.dispatchTouchEvent", { type, touchPoints: x === undefined ? [] : [{ x, y }] });
    await touch("touchStart", x0);
    for (let i = 1; i <= 8; i += 1) {
      await touch("touchMove", x0 - i * 12);
      await page.waitForTimeout(16);
    }
    await touch("touchEnd");
    await expect.poll(() => keys.evaluate((el) => el.scrollLeft)).toBeGreaterThan(0);
    await page.waitForTimeout(400);
    expect(sent()).toBe(0);
    await keys.evaluate((el) => {
      el.scrollLeft = 0;
    });
    await esc.tap();
    await expect.poll(sent).toBe(1);
    await page.waitForTimeout(400);
    expect(sent()).toBe(1);
  });

  test("W6e: in Watch, a grid wider than the screen puts a dot on More and says cropped in the status line", async ({ page }) => {
    await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "kb-term" });
    await expect(page.locator('[data-testid="kb-term-phone-more"]')).toHaveAttribute("data-cropped", "1");
    await page.locator('[data-testid="kb-term-phone-name"]').click();
    const hint = page.locator('[data-testid="kb-term-phone-cropped"]');
    await expect(hint).toBeVisible();
    await expect(hint).toHaveText("cropped");
    // The More sheet announces it politely and offers the way out.
    await page.locator('[data-testid="kb-term-phone-name"]').click();
    await openMore(page);
    await expect(page.locator('[data-testid="kb-term-more-live"]')).toHaveText("Terminal is cropped");
    await expect(page.locator(MORE_ROW.fit)).toBeVisible();
  });

  test("W6f: full screen keeps the keys and the composer (where the browser has full screen)", async ({ page }) => {
    await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "kb-term" });
    await openMore(page);
    const btn = page.locator(MORE_ROW.fullscreen);
    test.skip((await btn.count()) === 0, "this browser has no element full screen (iPhone Safari)");
    await btn.click();
    await expect(page.locator('[data-testid="kb-drive-keybar"]')).toBeVisible();
    await expect(page.locator('[data-testid="kb-drive-composer"], [data-testid="kb-drive-input"]').first()).toBeVisible();
  });
});

// FUWEBLAUNCH — the two launch controls on a phone: "New terminal" on
// /sessions and "Resume in a kb terminal" on the session page. The daemon's
// launch route and identity are mocked (the harness daemon has the terminal
// tier off); the stream is the same synthetic fake relay as above.
test.describe("FUWEBLAUNCH phone launch controls @phone", () => {
  type Post = Record<string, unknown>;

  async function admitAndMockLaunch(page: Page): Promise<Post[]> {
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = (await res.json()) as Record<string, unknown>;
      await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
    });
    const posted: Post[] = [];
    // Registered after installFakeTerminal's own /api/terms route, so it is
    // consulted first; everything but the POST falls through to the fake list.
    await page.route("**/api/terms", (route) => {
      if (route.request().method() === "POST") {
        posted.push(JSON.parse(route.request().postData() ?? "{}") as Post);
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ id: TERM_ID }),
        });
      }
      return route.fallback();
    });
    return posted;
  }

  async function noHorizontalScroll(page: Page): Promise<void> {
    const over = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(over).toBeLessThanOrEqual(1);
  }

  test("New session: the hub button and the launcher sheet fit the phone, a bad path sends nothing, a good one launches", async ({
    page,
  }) => {
    await installFakeTerminal(page, {});
    const posted = await admitAndMockLaunch(page);
    await page.goto(`${BASE}/terminals`);
    const open = page.locator('[data-testid="hub-new"]');
    await expect(open).toBeVisible({ timeout: 20_000 });
    expect((await open.boundingBox())!.height).toBeGreaterThanOrEqual(43);
    await open.click();
    await expect(page.locator('[data-testid="launch-dialog"]')).toBeVisible();
    await expect(page.locator("[data-kb-sheet]")).toHaveAttribute("data-detent", "full");
    await noHorizontalScroll(page);
    const vw = page.viewportSize()!.width;
    const field = (await page.locator('[data-testid="launch-cwd"]').boundingBox())!;
    expect(field.x + field.width).toBeLessThanOrEqual(vw + 1);
    expect(field.height).toBeGreaterThanOrEqual(43);

    await page.locator('[data-testid="launch-cwd"]').fill("relative/dir");
    await page.locator('[data-testid="launch-review"]').click();
    await expect(page.locator('[data-testid="launch-cwd-error"]')).toBeVisible();
    expect(posted).toEqual([]);

    await page.locator('[data-testid="launch-harness-codex"]').click();
    await page.locator('[data-testid="launch-cwd"]').fill("/synthetic");
    await page.locator('[data-testid="launch-review"]').click();
    await expect(page.locator('[data-testid="launch-confirm-cwd"]')).toContainText("/synthetic");
    expect(posted).toEqual([]);
    await page.locator('[data-testid="launch-confirm"]').click();
    await expect.poll(() => posted.length).toBe(1);
    expect(posted[0]).toEqual({ harness: "codex", cwd: "/synthetic" });
    // BSHELL: a launch lands on the terminal's own page.
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`), { timeout: 15_000 });
    await expect(page.locator(VP)).toBeVisible({ timeout: 30_000 });
    await noHorizontalScroll(page);
  });

  test("Go on: the door opens the prefilled launcher, and only the confirm launches the session", async ({ page }) => {
    await installFakeTerminal(page, {});
    const posted = await admitAndMockLaunch(page);
    // The session has no terminal before the launch, in the list as on its card.
    await page.route("**/api/terms", (route) =>
      route.request().method() === "GET" && posted.length === 0 ? route.fulfill({ json: { terms: [] } }) : route.fallback(),
    );
    const card: Record<string, unknown> = fixtureCard();
    card.terminal = { available: false, reason: "no live terminal", admitted: true };
    await page.route("**/api/sessions/*/card", (route) =>
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(card) }),
    );
    await page.route(`**/api/sessions/${SID}`, (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          id: "d1",
          kb: "mem",
          artifact_id: "a1",
          session_id: SID,
          started_at: 1760000000,
          ended_at: 1760000010,
          duration_ms: 10000,
          message_count: 1,
          memory_count: 0,
          source_relative: "t.html",
          display_name: "Synthetic T14 session",
          harness: "omp",
          cwd: "/synthetic",
          checks: [],
          unnamed_edits: [],
          unnamed_edits_total: 0,
          memory_ids: [],
        }),
      }),
    );
    await page.goto(`${BASE}/sessions/${SID}`);
    const go = page.locator('[data-testid="continue-in-terminal"]');
    await expect(go).toBeVisible({ timeout: 20_000 });
    await expect(go).toHaveText("Go on");
    expect((await go.boundingBox())!.height).toBeGreaterThanOrEqual(43);
    await go.click();
    await expect(page.locator('[data-testid="launch-dialog"]')).toBeVisible({ timeout: 15_000 });
    // The deep link was consumed: the URL is the bare hub and nothing was sent.
    await expect(page).toHaveURL(/\/terminals$/);
    expect(posted).toEqual([]);
    await expect(page.locator('[data-testid="launch-review"]')).toBeEnabled({ timeout: 15_000 });
    await page.locator('[data-testid="launch-review"]').click();
    await expect(page.locator('[data-testid="launch-confirm-cwd"]')).toContainText("/synthetic");
    expect(posted).toEqual([]);
    await page.locator('[data-testid="launch-confirm"]').click();
    await expect.poll(() => posted.length).toBe(1);
    expect(posted[0]).toEqual({ harness: "omp", cwd: "/synthetic", handoff_from: SID });
    await expect(page.locator(VP)).toBeVisible({ timeout: 30_000 });
    await noHorizontalScroll(page);
  });
});

// FUPHONEMODE - the panel's own phone predicate (a coarse pointer with a short
// viewport is a phone even past the 860 px width breakpoint) and iOS Back.
async function openAt(page: Page, size: { width: number; height: number }, opts: Record<string, unknown> = {}): Promise<Stats> {
  await page.setViewportSize(size);
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 300, drive: true, ...opts })) as Stats;
  await page.goto(`${BASE}/sessions/${SID}`);
  await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 15_000 });
  await page.locator('[data-testid="continue-in-terminal"]').click();
  return stats;
}

test.describe("FUPHONEMODE landscape phone and iOS Back @phone", () => {
  test("PHONE-2: a touch phone in landscape (915x412) gets the Sheet and Drive, with the grid controls folded away", async ({ page }) => {
    await openAt(page, { width: 915, height: 412 });
    await expect(page.locator("[data-kb-sheet]")).toBeAttached({ timeout: 15_000 });
    await expect(page.locator('[data-testid="kb-drive"]')).toBeVisible();
    await expect(page.locator('[data-testid="kb-drive-keybar"]')).toBeVisible();
    await expect(page.locator('[data-testid="kb-drive-composer"]')).toBeVisible();
    // The dock keeps the key bar and the composer; it has no Fit row (the landscape Fit floats over the pane).
    await expect(page.locator('[data-testid="kb-drive-fit"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="kb-drive-fit-land"]')).toBeVisible();
    await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
  });

  test("PHONE-2 negative control: a touch screen with a tall landscape viewport (1280x720) keeps the desktop panel", async ({ page }) => {
    await openAt(page, { width: 1280, height: 720 });
    await expect(page.locator('[data-testid="kb-terminal"]')).toBeVisible({ timeout: 15_000 });
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
    await expect(page.locator('[data-testid="kb-drive"]')).toHaveCount(0);
  });

  test("PHONE-4: without CloseWatcher the sheet owns one history entry; Back closes it and the page stays", async ({ page }) => {
    await page.addInitScript(() => {
      delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
    });
    await installFakeTerminal(page, { total: 300, seedLines: 300 });
    await page.goto(`${BASE}/sessions/${SID}`);
    await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 15_000 });
    const before = await page.evaluate(() => history.length);
    await page.locator('[data-testid="continue-in-terminal"]').click();
    await expect(page.locator("[data-kb-sheet]")).toBeAttached({ timeout: 15_000 });
    // One entry for the /term/:id page, one for the sheet.
    expect(await page.evaluate(() => history.length)).toBe(before + 2);
    await page.evaluate(() => history.back());
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
    // Back closes the sheet and the terminal page hands over to the session page.
    await expect(page).toHaveURL(new RegExp(`/sessions/${SID}$`));
    await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeAttached();
  });

  test("PHONE-4: closing with the sheet's own button pops its entry, so Back later leaves nothing behind", async ({ page }) => {
    await page.addInitScript(() => {
      delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
    });
    await installFakeTerminal(page, { total: 300, seedLines: 300 });
    await page.goto(`${BASE}/sessions/${SID}`);
    await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 15_000 });
    await page.locator('[data-testid="continue-in-terminal"]').click();
    await expect(page.locator("[data-kb-sheet]")).toBeAttached({ timeout: 15_000 });
    await page.locator('[data-testid="kb-term-close"]').click();
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
    // The button goes to the Terminals page, as on a computer; a Back (the test above) to the session page.
    await expect(page).toHaveURL(`${BASE}/terminals`);
    await expect.poll(() => page.evaluate(() => (history.state as { kbSheet?: string } | null)?.kbSheet ?? null)).toBeNull();
  });
});

test.describe("FUTERMLIST terminals list @phone", () => {
  async function admitWithUnboundRow(page: Page): Promise<string[]> {
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = (await res.json()) as Record<string, unknown>;
      await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
    });
    const kills: string[] = [];
    // Registered after installFakeTerminal's routes, so it is consulted first.
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [
            {
              id: TERM_ID,
              harness: "omp",
              cwd: "/synthetic",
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
            },
          ],
        }),
      });
    });
    await page.route("**/api/terms/*/kill", (route) => {
      kills.push(`${route.request().method()} ${new URL(route.request().url()).pathname} ${route.request().headers()["x-kb-intent"] ?? ""}`);
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ exit_code: null }) });
    });
    return kills;
  }

  test("from /terminals, tap a running unbound terminal: the sheet opens at /terminals/<id>, and a reload reopens it", async ({ page }) => {
    await installFakeTerminal(page, {});
    await admitWithUnboundRow(page);
    await page.goto(`${BASE}/terminals`);
    const row = page.locator(`[data-testid="hub-row"][data-term="${TERM_ID}"]`);
    await expect(row).toBeVisible({ timeout: 20_000 });
    await row.click();
    await expect(page.locator(VP)).toBeVisible({ timeout: 30_000 });
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await page.reload();
    await expect(page.locator(VP)).toBeVisible({ timeout: 30_000 });
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
  });

  test("End in the sheet: Cancel sends nothing, Confirm sends exactly one kill with the intent header, and the sheet stays until the stream ends it", async ({ page }) => {
    await installFakeTerminal(page, {});
    const kills = await admitWithUnboundRow(page);
    await page.goto(`${BASE}/sessions?term=${TERM_ID}`);
    await expect(page.locator(VP)).toBeVisible({ timeout: 30_000 });
    // PHUI-TERM: End is the More sheet's last row (no End button in the title bar); the host keeps the confirm.
    await expect(page.locator('[data-testid="kb-term-phone-bar"] [data-testid="kb-term-end"]')).toHaveCount(0);
    await tapMoreRow(page, "end");
    await page.locator(".confirm__cancel").click();
    await page.waitForTimeout(300);
    expect(kills).toEqual([]);
    await tapMoreRow(page, "end");
    await page.locator(".confirm__go").click();
    await expect.poll(() => kills.length).toBe(1);
    expect(kills[0]).toBe(`POST /api/terms/${TERM_ID}/kill terminal`);
    // The client never ends the panel itself.
    await expect(page.locator(VP)).toBeVisible();
  });
});

// FUPHONELINKS — a tap on a URL in the Watch grid opens it (the scroller owns every
// gesture, so xterm's own link click never fires on a phone). Real touch input:
// page.touchscreen.tap produces trusted touch + pointer events.
test.describe("FUPHONELINKS tap to open @phone", () => {
  const URL_TEXT = "https://example.com/fuphonelinks-e2e";

  /** Viewport coordinates of a cell inside the rendered URL, from the DOM renderer's row. */
  async function urlPoint(page: Page): Promise<{ x: number; y: number }> {
    await expect
      .poll(() => page.evaluate((t) => [...document.querySelectorAll(".xterm-rows > div")].some((r) => r.textContent?.includes(t)), URL_TEXT))
      .toBe(true);
    return page.evaluate((t) => {
      const row = [...document.querySelectorAll(".xterm-rows > div")].find((r) => r.textContent?.includes(t)) as HTMLElement;
      const cols = Number(document.querySelector("[data-kb-term-viewport]")!.getAttribute("data-kb-term-cols"));
      const screen = document.querySelector(".xterm-screen") as HTMLElement;
      const cellW = screen.getBoundingClientRect().width / cols;
      const idx = (row.textContent ?? "").indexOf("https://");
      const r = row.getBoundingClientRect();
      return { x: screen.getBoundingClientRect().left + (idx + 4) * cellW, y: r.top + r.height / 2 };
    }, URL_TEXT);
  }

  test("a real tap on a rendered URL opens it in a new tab; a pan across it does not", async ({ page }) => {
    await page.context().route("https://example.com/**", (r) => r.fulfill({ status: 200, contentType: "text/html", body: "<title>ok</title>" }));
    await openPhone(page, { total: 200, seedLines: 200, tailText: `open ${URL_TEXT} now\r\n` });
    const p = await urlPoint(page);

    const before = page.context().pages().length;
    // A vertical drag that starts on the URL scrolls; it must not open anything.
    await drag(page, { x0: p.x, y0: p.y, x1: p.x, y1: p.y + 30, holdMs: 100 });
    // A link opens synchronously in the pointerup handler, so a pop-up would already exist by the
    // time a round trip through the page returns (same CDP channel, in order): wait for that, not a timer.
    await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
    expect(page.context().pages().length).toBe(before);

    const p2 = await urlPoint(page);
    const popupP = page.context().waitForEvent("page");
    await page.touchscreen.tap(p2.x, p2.y);
    const popup = await popupP;
    await expect.poll(() => popup.url(), { timeout: 15_000 }).toBe(URL_TEXT);
    await popup.close();
    // The phone view is still the Watch grid: the tap was not sent as a click to the page.
    await expect(page.locator(VP)).toBeVisible();
  });

  // FUMINPHONE: a still tap on a URL opens it and nothing else - no byte reaches the pty.
  test("a still tap on a URL sends nothing to the pty", async ({ page }) => {
    await page.context().route("https://example.com/**", (r) => r.fulfill({ status: 200, contentType: "text/html", body: "<title>ok</title>" }));
    const stats = await openPhone(page, { total: 200, seedLines: 200, tailText: `open ${URL_TEXT} now\r\n` });
    const p = await urlPoint(page);
    const popupP = page.context().waitForEvent("page");
    await page.touchscreen.tap(p.x, p.y);
    const popup = await popupP;
    await popup.close();
    expect(stats.inputs).toEqual([]);
  });

  test("a real tap on a labelled link opens the address behind the label, and no dialog asks", async ({ page }) => {
    await page.context().route("https://example.com/**", (r) => r.fulfill({ status: 200, contentType: "text/html", body: "<title>ok</title>" }));
    const asked: string[] = [];
    page.on("dialog", (d) => {
      asked.push(d.message());
      void d.dismiss();
    });
    const label = "https://label.invalid/";
    const stats = await openPhone(page, { total: 200, seedLines: 200, tailText: `\x1b]8;;${URL_TEXT}\x07${label} ${URL_TEXT}\x1b]8;;\x07\r\n` });
    const p = await urlPoint(page);
    const popupP = page.context().waitForEvent("page");
    await page.touchscreen.tap(p.x, p.y);
    const popup = await popupP;
    await expect.poll(() => popup.url(), { timeout: 15_000 }).toBe(URL_TEXT);
    await popup.close();
    expect(asked).toEqual([]);
    expect(stats.inputs).toEqual([]);
  });
});

// The scroller captures the pointer, so only it knows a tap on a picture from a drag that starts there.
test.describe("a picture in the phone's terminal @phone", () => {
  test("a drag from it scrolls, a real tap opens the viewer, Tab stays inside and Escape closes only the viewer", async ({ page }) => {
    const fake = new GfxFake({ cols: 40, rows: 24 });
    const id = 0x3a7f21;
    fake.def({ id, png: quadPng(640, 360), cols: 30, rows: 8 });
    fake.push("earlier output\r\n".repeat(80) + placeholderRows(id, 30, 8, 3) + "later output\r\n".repeat(4));
    await fake.install(page);
    await page.goto(`${BASE}/sessions/${SID}`);
    await page.locator('[data-testid="continue-in-terminal"]').click();
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    const picture = page.locator(".kbgfx-img");
    const viewer = page.getByRole("dialog", { name: "Picture" });
    const middle = async (): Promise<{ x: number; y: number }> => {
      await expect(picture).toBeVisible();
      const b = (await picture.boundingBox())!;
      return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
    };

    const from = await middle();
    const vy = await num(page, "vy");
    await drag(page, { x0: from.x, y0: from.y, x1: from.x, y1: from.y + 40, holdMs: 150 });
    await expect.poll(() => num(page, "vy")).toBeLessThan(vy);
    // The viewer opens in the task after the release: two frames later it would be there.
    await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
    await expect(viewer).toHaveCount(0);

    const at = await middle();
    await page.touchscreen.tap(at.x, at.y);
    await expect(viewer).toBeVisible();
    await expect(viewer).toBeFocused();
    const { width, height } = page.viewportSize()!;
    const shown = (await viewer.locator("img").boundingBox())!;
    expect(shown.x).toBeGreaterThanOrEqual(0);
    expect(shown.y).toBeGreaterThanOrEqual(0);
    expect(shown.x + shown.width).toBeLessThanOrEqual(width);
    expect(shown.y + shown.height).toBeLessThanOrEqual(height);
    const close = page.getByRole("button", { name: "Close picture" });
    const box = (await close.boundingBox())!;
    expect(Math.min(box.width, box.height)).toBeGreaterThanOrEqual(44);
    for (const key of ["Shift+Tab", "Tab", "Tab"]) {
      await page.keyboard.press(key);
      await expect(close).toBeFocused();
    }
    await page.keyboard.press("Escape");
    await expect(viewer).toHaveCount(0);
    await expect(page.locator("[data-kb-sheet]")).toBeVisible();

    await page.touchscreen.tap(at.x, at.y);
    await expect(viewer).toBeVisible();
    await close.tap();
    await expect(viewer).toHaveCount(0);
  });
});

// FUMINPHONE (FUTERMFULL follow-up) - the Full screen button really enters element
// full screen on an Android-class phone and the same button leaves it.
test.describe("FUMINPHONE full screen button @phone", () => {
  test("a real tap on Full shows the whole page full screen; Exit leaves it", async ({ page }, testInfo) => {
    test.skip(testInfo.project.name !== "chromium-pixel7", "only Android Chrome has element full screen on the phone view");
    await openPhone(page, { total: 300, seedLines: 300, drive: true, gridOwner: "kb-term" });
    // PHUI-TERM: Full screen is a More row; it closes the sheet and toggles. The label follows the state.
    await openMore(page);
    const btn = page.locator(MORE_ROW.fullscreen);
    await expect(btn).toHaveText("Full screen");
    await btn.tap();
    await expect
      .poll(() => page.evaluate(() => document.fullscreenElement === document.documentElement), { timeout: 10_000 })
      .toBe(true);
    await openMore(page);
    await expect(btn).toHaveText("Exit full screen");
    await expect(btn).not.toHaveAttribute("aria-pressed", /.*/);
    // The dock has no Fit row at any time, and nothing was sent to the pty.
    await expect(page.locator('[data-testid="kb-drive-fit"]')).toHaveCount(0);
    await btn.tap();
    await expect.poll(() => page.evaluate(() => document.fullscreenElement === null), { timeout: 10_000 }).toBe(true);
    await openMore(page);
    await expect(btn).toHaveText("Full screen");
    await closeMore(page);
  });
});

// POLISH1 — the /terminals hub keeps the page's horizontal inset on a phone:
// its heading and rows must not touch the screen's left edge, and the New
// session button must stay inside the viewport.
test.describe("POLISH1 terminals list inset @phone", () => {
  test("the hub heading and rows start at the page inset and the New session button fits", async ({ page }) => {
    await installFakeTerminal(page, {});
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = (await res.json()) as Record<string, unknown>;
      await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
    });
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [
            {
              id: TERM_ID,
              harness: "omp",
              cwd: "/synthetic",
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
            },
          ],
        }),
      });
    });
    await page.goto(`${BASE}/terminals`);
    const row = page.locator(`[data-testid="hub-row"][data-term="${TERM_ID}"]`);
    const open = page.locator('[data-testid="hub-new"]');
    await expect(row).toBeVisible({ timeout: 20_000 });
    await expect(open).toBeVisible();
    const heading = page.locator(".kb-hub__title");
    const edge = async (l: import("@playwright/test").Locator) =>
      await l.evaluate((el) => {
        const b = el.getBoundingClientRect();
        return { left: b.left, right: b.right, height: b.height };
      });
    const vw = page.viewportSize()!.width;
    const h = await edge(heading);
    const r = await edge(row);
    const n = await edge(open);
    expect(h.left).toBeGreaterThan(0);
    expect(r.left).toBeGreaterThanOrEqual(h.left - 1);
    expect(n.right).toBeLessThanOrEqual(vw);
    expect(n.height).toBeGreaterThanOrEqual(43);
  });
});

// POLISH2 - a landscape phone keeps at least half the sheet for the terminal:
// the key row and the quick replies share one scrolling row, and the composer
// is one line with the attach button and Send beside it.
test.describe("POLISH2 landscape phone dock @phone", () => {
  const box = async (page: Page, sel: string) => {
    const b = await page.locator(sel).first().boundingBox();
    expect(b, sel).not.toBeNull();
    return b!;
  };
  const centreY = (b: { y: number; height: number }) => b.y + b.height / 2;

  test("POLISH2: at 915x412 the Watch pane is at least half the sheet and every control stays reachable", async ({ page }) => {
    await openAt(page, { width: 915, height: 412 });
    await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('[data-testid="kb-drive-composer"]')).toBeVisible();
    // The last quick reply sits at the end of the key row: scroll it into view.
    await page.locator('[data-testid="kb-drive-keys"]').evaluate((el) => {
      el.scrollLeft = el.scrollWidth;
    });
    const sheet = await box(page, "[data-kb-sheet]");
    const watch = await box(page, ".kb-term-phone__watch");
    const share = watch.height / sheet.height;
    expect(share, `watch ${watch.height} of sheet ${sheet.height}`).toBeGreaterThanOrEqual(0.5);
    const vp = page.viewportSize()!;
    for (const id of ["kb-drive-keybar", "kb-drive-reply-0", "kb-drive-input", "kb-drive-send"]) {
      await expect(page.locator(`[data-testid="${id}"]`)).toBeVisible();
      const b = await box(page, `[data-testid="${id}"]`);
      expect(b.y, id).toBeGreaterThanOrEqual(0);
      expect(b.y + b.height, id).toBeLessThanOrEqual(vp.height + 1);
      expect(b.x + b.width, id).toBeLessThanOrEqual(vp.width + 1);
    }
    // A reply chip shares the key row; the textarea and Send share the composer row.
    await expect(async () => {
      const parts = {
        key: '[data-testid="kb-drive-key-Enter"]',
        reply: '[data-testid="kb-drive-reply-0"]',
        input: '[data-testid="kb-drive-input"]',
        send: '[data-testid="kb-drive-send"]',
      };
      const { key, reply, input, send } = await boxesOf(page, parts, { first: true });
      expect(Math.abs(centreY(key) - centreY(reply))).toBeLessThanOrEqual(3);
      expect(Math.abs(centreY(input) - centreY(send))).toBeLessThanOrEqual(4);
    }).toPass(SETTLE);
  });

  // BPHONE (c): the commands sheet is capped at half the viewport; in landscape its head folds to one
  // 44 px row, the search field sits behind a toggle, and three whole 44 px rows show.
  test("BPHONE: at 915x412 the open commands sheet shows three whole 44 px rows and the Search toggle reveals the field", async ({ page }, info) => {
    test.skip(info.project.name !== "chromium-pixel7", "Android Chrome only");
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = (await res.json()) as Record<string, unknown>;
      await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
    });
    await page.route("**/api/terms/commands", async (route) => {
      const items = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"].map((n) => ({
        id: `bp-${n}`,
        kind: "command",
        label: `/bp-${n}`,
        text: `/bp-${n}`,
        mode: "paste",
        origin: "default",
      }));
      await route.fulfill({ json: { rev: 1, harnesses: { claude: { groups: [{ id: "bphone-e2e", label: "BPHONE e2e", origin: "default", items }] } } } });
    });
    await openAt(page, { width: 915, height: 412 }, { harness: "claude" });
    await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
    const share = async (): Promise<number> => (await box(page, ".kb-term-phone__watch")).height / (await box(page, "[data-kb-sheet]")).height;
    const tap = async (sel: string): Promise<void> => {
      const b = await box(page, sel);
      await page.touchscreen.tap(b.x + b.width / 2, b.y + b.height / 2);
    };
    // PHUI-TERM: no Cmds key; the More sheet's Commands row opens the sheet.
    await tapMoreRow(page, "commands");
    const sheet = page.locator('[data-testid="kb-drive-cmdsheet"]');
    await expect(sheet).toBeVisible();
    await expect(page.locator('[data-testid="kb-cmdp-row"]').first()).toContainText("/bp-alpha");
    // Three whole rows inside the list's own viewport, each a 44 px target.
    const list = await box(page, ".kb-cmdp--sheet");
    const rows = await page.locator('[data-testid="kb-cmdp-row"]').evaluateAll((els) =>
      els.map((e) => {
        const r = e.getBoundingClientRect();
        return { top: r.top, bottom: r.bottom, height: r.height };
      }),
    );
    const whole = rows.filter((r) => r.top >= list.y - 0.5 && r.bottom <= list.y + list.height + 0.5);
    expect(whole.length, JSON.stringify({ list, rows })).toBeGreaterThanOrEqual(3);
    for (const r of whole) expect(r.height).toBeGreaterThanOrEqual(43.5);
    // The search field is behind a toggle, not in the tab order while hidden.
    const toggle = page.locator('[data-testid="kb-cmdp-searchtoggle"]');
    await expect(toggle).toBeVisible();
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(page.locator(".kb-cmdp__search")).toHaveCount(0);
    expect((await toggle.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    expect(await share()).toBeGreaterThanOrEqual(0.5);
    await tap('[data-testid="kb-cmdp-searchtoggle"]');
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator(".kb-cmdp__search")).toBeVisible();
    // An overlay still: opening the field does not resize the Watch pane.
    expect(await share()).toBeGreaterThanOrEqual(0.5);
  });

  test("POLISH2 negative control: portrait 412x839 keeps the replies row above the key bar and the composer on ONE line (attach, field, Send)", async ({ page }) => {
    await openAt(page, { width: 412, height: 839 });
    await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('[data-testid="kb-drive-input"]')).toBeVisible();
    const keys = await box(page, '[data-testid="kb-drive-keybar"]');
    const reply = await box(page, '[data-testid="kb-drive-reply-0"]');
    const attach = await box(page, '[data-testid="kb-drive-attach"]');
    const input = await box(page, '[data-testid="kb-drive-input"]');
    const send = await box(page, '[data-testid="kb-drive-send"]');
    // PHUI-TERM: top to bottom the replies, the key bar, then the one-line composer.
    expect(keys.y).toBeGreaterThan(reply.y + reply.height - 1);
    expect(input.y).toBeGreaterThan(keys.y + keys.height - 1);
    expect(Math.abs(send.y + send.height / 2 - (input.y + input.height / 2))).toBeLessThanOrEqual(2);
    expect(Math.abs(attach.y + attach.height / 2 - (input.y + input.height / 2))).toBeLessThanOrEqual(2);
    expect(attach.x + attach.width).toBeLessThanOrEqual(input.x + 1);
    expect(send.x).toBeGreaterThanOrEqual(input.x + input.width - 1);
    // One line of text to start (44 px), as the paper says.
    expect(input.height).toBeLessThanOrEqual(60);
  });
});

// FUMINLIST - the phone sheet's terminal switcher with two listed terminals:
// switching in the sheet moves /term/<id> to the other id. Switching PUSHES a
// history entry, so Back first returns to the previous terminal and a second
// Back leaves the terminal page.
test.describe("FUMINLIST two-terminal switcher @phone", () => {
  const OTHER_ID = "t-e2f";
  const termRow = (id: string, cwd: string) => ({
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

  async function openFirst(page: Page): Promise<void> {
    await installFakeTerminal(page, { total: 300, seedLines: 300 });
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = (await res.json()) as Record<string, unknown>;
      await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
    });
    // Registered after installFakeTerminal's routes, so it is consulted first.
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ terms: [termRow(TERM_ID, "/synthetic/one"), termRow(OTHER_ID, "/synthetic/two")] }),
      });
    });
    await page.goto(`${BASE}/terminals`);
    const first = page.locator(`[data-testid="hub-row"][data-term="${TERM_ID}"]`);
    await expect(first).toBeVisible({ timeout: 20_000 });
    await first.click();
    await expect(page.locator("[data-kb-sheet]")).toBeAttached({ timeout: 15_000 });
    await expect.poll(() => new URL(page.url()).pathname).toBe(`/terminals/${TERM_ID}`);
  }

  test("full screen is the whole page's: End's question and the panels show in it, and another terminal keeps it", async ({ page }, testInfo) => {
    test.skip(testInfo.project.name !== "chromium-pixel7", "only Android Chrome has element full screen on the phone view");
    await openFirst(page);
    const full = (): Promise<boolean> => page.evaluate(() => document.fullscreenElement === document.documentElement);
    /** What a finger would press at its middle is the element itself: nothing lies over it. */
    const onTop = (sel: string): Promise<boolean> =>
      page.locator(sel).evaluate((el) => {
        const r = el.getBoundingClientRect();
        return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
      });
    await openMore(page);
    await page.locator(MORE_ROW.fullscreen).tap();
    await expect.poll(full, { timeout: 10_000 }).toBe(true);

    await openMore(page);
    await page.locator(MORE_ROW.end).tap();
    const question = page.locator(".confirm-sheet");
    await expect(question).toBeVisible();
    await expect.poll(() => onTop(".confirm-sheet")).toBe(true);
    await question.getByRole("button", { name: "Cancel" }).tap();
    await expect(question).toHaveCount(0);

    await openMore(page);
    await page.locator(MORE_ROW.panels).tap();
    await expect(page.locator('[data-testid="term-sheet"]')).toHaveAttribute("data-open", "1");
    await expect.poll(() => onTop('[data-testid="term-sheet"]')).toBe(true);
    await page.locator('[data-testid="term-sheet-handle"]').tap();
    await expect(page.locator('[data-testid="term-sheet"]')).toHaveAttribute("data-open", "0");
    expect(await full()).toBe(true);

    await page.locator('[data-testid="kb-term-phone-bar"] [data-testid="kb-term-switcher-btn"]').tap();
    await page.locator(`[data-testid="kb-term-switcher-row"][data-term="${OTHER_ID}"]`).tap();
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-term", OTHER_ID);
    expect(await full()).toBe(true);
    await openMore(page);
    await expect(page.locator(MORE_ROW.fullscreen)).toHaveText("Exit full screen");
    await page.locator(MORE_ROW.fullscreen).tap();
    await expect.poll(full, { timeout: 10_000 }).toBe(false);
  });

  test("switching terminals in the sheet makes /term/<id> follow", async ({ page }) => {
    await openFirst(page);
    const at = () => new URL(page.url()).pathname;

    // PHUI-TERM: the title bar's Terminals button (the old <select> is gone) opens the switcher list.
    const sw = page.locator('[data-testid="kb-term-phone-bar"] [data-testid="kb-term-switcher-btn"]');
    await expect(sw).toBeVisible({ timeout: 15_000 });
    await sw.click();
    await expect(page.locator('[data-testid="kb-term-switcher-row"]')).toHaveCount(2);
    await page.locator(`[data-testid="kb-term-switcher-row"][data-term="${OTHER_ID}"]`).click();
    await expect.poll(at).toBe(`/terminals/${OTHER_ID}`);
    await expect(page.locator("[data-kb-sheet]")).toBeAttached();
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-term", OTHER_ID);

    // Back #1 undoes the switch (the switch pushed an entry): same sheet, first terminal.
    await page.goBack();
    await expect.poll(at).toBe(`/terminals/${TERM_ID}`);
    await expect(page.locator("[data-kb-sheet]")).toBeAttached();
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-term", TERM_ID);
    // Back #2 leaves the terminal page.
    await page.goBack();
    // The hub is where this test entered (the list moved off /sessions).
    await expect.poll(at).toBe("/terminals");
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
    await expect(page.locator('[data-testid="term-shell"]')).toHaveCount(0);
  });
});

// BSHELL — the phone layer of /term/:id: the panel keeps its own full-bleed
// sheet, the shell adds ONE non-modal bottom layer whose tabs mount only while
// it is expanded, and leaving the page goes back to the session.
test.describe("BSHELL phone tab sheet @phone", () => {
  test("the handle expands to tabs and collapses; Back leaves the pane", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 300 });
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = (await res.json()) as Record<string, unknown>;
      await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
    });
    await page.goto(`${BASE}/sessions/${SID}`);
    await page.locator('[data-testid="continue-in-terminal"]').click();
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-kb-term-layout", "phone", { timeout: 15_000 });
    await expect(page.locator("[data-kb-sheet]")).toBeAttached({ timeout: 15_000 });
    const handle = page.locator('[data-testid="term-sheet-handle"]');
    await expect(handle).toHaveAttribute("aria-expanded", "false");
    await expect(page.locator('[data-testid="conv-rail"]')).toHaveCount(0);
    await handle.click();
    await expect(handle).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator('[data-testid="term-sheet"] [role="tab"]')).toHaveCount(6);
    await expect(page.locator('[data-testid="conv-rail"]')).toBeVisible();
    await handle.click();
    await expect(page.locator('[data-testid="conv-rail"]')).toHaveCount(0);
    await page.goBack();
    await expect(page).toHaveURL(new RegExp(`/sessions/${SID}$`));
    await expect(page.locator('[data-testid="term-shell"]')).toHaveCount(0);
  });
});

// PHIN0 - direct typing behind the hidden pref (`kb.term.phoneDirect`). The pref is
// seeded by an init script (the same storage `?direct=1` writes). Android Chrome only:
// the IME behaviour of Android Firefox is measured by hand with `?inputdebug=1`.
test.describe("PHIN0 phone direct typing @phone", () => {
  const PROXY = "[data-kb-term-input]";
  const typed = (stats: Stats): string =>
    stats.inputs
      .map((f) => JSON.parse(f) as { t: string; data?: string })
      .filter((m) => m.t === "input")
      .map((m) => m.data ?? "")
      .join("");

  async function direct(page: Page, on: boolean): Promise<Stats> {
    if (on) await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "1"));
    return openPhone(page, { total: 500, seedLines: 500 });
  }
  async function tapGrid(page: Page): Promise<void> {
    const vis = (await page.locator(".kb-term-phone__watch").boundingBox())!;
    await page.touchscreen.tap(vis.x + 60, vis.y + 60);
  }

  test.beforeEach(({}, info) => {
    test.skip(info.project.name !== "chromium-pixel7", "Android Chrome only");
  });

  test("a real tap on the grid focuses the input proxy (the touch sequence is not cancelled)", async ({ page }) => {
    const stats = await direct(page, true);
    await expect(page.locator(PROXY)).toHaveCount(1);
    await tapGrid(page);
    await expect.poll(() => page.evaluate(() => document.activeElement?.hasAttribute("data-kb-term-input") ?? false)).toBe(true);
    expect(stats.inputs).toEqual([]);
  });

  // A headless browser has no soft keyboard: a shorter viewport stands for it, and the focus events for what it does.
  test("a tap leaves the focus alone while the keyboard is up, and asks for it again once it is down", async ({ page }) => {
    await direct(page, true);
    const whole = page.viewportSize()!;
    await tapGrid(page);
    await expect(page.locator(PROXY)).toBeFocused();
    await page.evaluate((sel) => {
      const log: string[] = [];
      (window as unknown as { __focus: string[] }).__focus = log;
      for (const t of ["blur", "focus"]) document.querySelector(sel)!.addEventListener(t, () => log.push(t));
      document.addEventListener("click", () => log.push("click"));
    }, PROXY);
    const log = (): Promise<string[]> => page.evaluate(() => (window as unknown as { __focus: string[] }).__focus);
    const forget = (): Promise<void> => page.evaluate(() => void (window as unknown as { __focus: string[] }).__focus.splice(0));
    await page.setViewportSize({ width: whole.width, height: whole.height - 200 });
    await page.waitForTimeout(800); // longer than a keyboard takes to come up
    await tapGrid(page);
    await expect.poll(log).toEqual(["click"]);
    await forget();
    await page.setViewportSize(whole);
    await tapGrid(page);
    await expect.poll(log).toEqual(["blur", "focus", "click"]);
    await expect(page.locator(PROXY)).toBeFocused();
  });

  test("inserted text reaches the pty as input frames", async ({ page }) => {
    const stats = await direct(page, true);
    await tapGrid(page);
    await expect(page.locator(PROXY)).toBeFocused();
    await page.keyboard.insertText("hello");
    await expect.poll(() => typed(stats)).toBe("hello");
  });

  test("a composition wor -> world is sent without duplicated text", async ({ page }) => {
    const stats = await direct(page, true);
    await tapGrid(page);
    await expect(page.locator(PROXY)).toBeFocused();
    await page.evaluate(() => {
      const el = document.querySelector("[data-kb-term-input]") as HTMLTextAreaElement;
      const input = (v: string) => {
        el.value = v;
        el.dispatchEvent(new InputEvent("input", { inputType: "insertCompositionText", isComposing: true, bubbles: true }));
      };
      el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      input("wor");
      input("world");
      el.dispatchEvent(new CompositionEvent("compositionend", { data: "world", bubbles: true }));
    });
    await expect.poll(() => typed(stats)).toBe("world");
    // and nothing more arrives afterwards
    await page.waitForTimeout(300);
    expect(typed(stats)).toBe("world");
  });

  test("a suggestion takes the place of the letter before the caret, and Backspace still deletes one", async ({ page }) => {
    const stats = await direct(page, true);
    await tapGrid(page);
    await expect(page.locator(PROXY)).toBeFocused();
    await page.keyboard.insertText("e");
    await page.evaluate(() => {
      const el = document.querySelector("[data-kb-term-input]") as HTMLTextAreaElement;
      el.setRangeText("\u00e8", Math.max(0, el.value.length - 1), el.value.length, "end");
      el.dispatchEvent(new InputEvent("input", { inputType: "insertReplacementText", bubbles: true }));
    });
    await expect.poll(() => typed(stats)).toBe("e\x7f\u00e8");
    await page.keyboard.press("Backspace");
    await expect.poll(() => typed(stats)).toBe("e\x7f\u00e8\x7f");
  });

  test("Backspace is a DEL byte", async ({ page }) => {
    const stats = await direct(page, true);
    await tapGrid(page);
    await expect(page.locator(PROXY)).toBeFocused();
    await page.keyboard.press("Backspace");
    await expect.poll(() => typed(stats)).toBe("\x7f");
  });

  test("flag off: a tap leaves no proxy and sends nothing", async ({ page }) => {
    const stats = await direct(page, false);
    await tapGrid(page);
    await page.waitForTimeout(300);
    await expect(page.locator(PROXY)).toHaveCount(0);
    expect(stats.inputs).toEqual([]);
  });
});

// PHIN1 - cursor-follow for direct typing. Android Chrome only (Playwright cannot raise a real
// soft keyboard; a shorter viewport is the layout-resize variant Android Firefox produces, and the
// visual-resize variant is covered by the jsdom geometry tables). Real timers throughout: the
// fixture's stream and the sheet run on timers a paused page.clock would freeze.
test.describe("PHIN1 phone cursor-follow @phone", () => {
  const PROXY = "[data-kb-term-input]";
  const WATCH = ".kb-term-phone__watch";

  async function directWith(page: Page, tailText: string): Promise<Stats> {
    await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "1"));
    return openPhone(page, { total: 500, seedLines: 500, tailText });
  }
  async function tapGrid(page: Page): Promise<void> {
    const vis = (await page.locator(WATCH).boundingBox())!;
    await page.touchscreen.tap(vis.x + 60, vis.y + 60);
    await expect(page.locator(PROXY)).toBeFocused();
  }
  const visualViewportResize = (page: Page): Promise<void> =>
    page.evaluate(() => void window.visualViewport?.dispatchEvent(new Event("resize")));

  test.beforeEach(({}, info) => {
    test.skip(info.project.name !== "chromium-pixel7", "Android Chrome only");
  });

  test("a shorter viewport keeps the typing cursor inside the Watch box", async ({ page }) => {
    // The cursor is parked on screen row 5, which a short viewport clips off the top.
    await directWith(page, "\x1b[5;1Hab");
    await tapGrid(page);
    await page.setViewportSize({ width: 412, height: 640 }) // the page chrome alone needs ~420: shorter collapses the Watch box to 0;
    await page.keyboard.insertText("x");
    await expect
      .poll(async () => {
        const p = await page.locator(PROXY).boundingBox();
        const w = await page.locator(WATCH).boundingBox();
        const diag = await page.evaluate(() => ({
          mb: (document.querySelector(".kb-term-phone__wrap") as HTMLElement | null)?.style.marginBottom ?? null,
          wrapH: document.querySelector(".kb-term-phone__wrap")?.getBoundingClientRect().height ?? null,
          vv: window.visualViewport ? [window.visualViewport.offsetTop, window.visualViewport.height] : null,
          inner: window.innerHeight,
          focused: document.activeElement?.hasAttribute("data-kb-term-input") ?? false,
        }));
        if (!p || !w) return `missing p=${JSON.stringify(p)} w=${JSON.stringify(w)} ${JSON.stringify(diag)}`;
        const ok = w.height > 40 && p.y >= w.y - 1 && p.y + p.height <= w.y + w.height + 1;
        return ok ? "inside" : `outside p=${JSON.stringify(p)} w=${JSON.stringify(w)} ${JSON.stringify(diag)}`;
      })
      .toBe("inside");
  });

  test("a cursor at a far column pans the grid to it", async ({ page }) => {
    await directWith(page, "x".repeat(110));
    expect(await num(page, "sl")).toBe(0);
    await tapGrid(page);
    await expect.poll(() => num(page, "sl")).toBeGreaterThan(100);
  });

  test("a manual pan suspends follow for 2 s", async ({ page }) => {
    await directWith(page, "x".repeat(110));
    await tapGrid(page);
    await expect.poll(() => num(page, "sl")).toBeGreaterThan(300);
    const followed = await num(page, "sl");
    await drag(page, { x0: 100, y0: 300, x1: 300, y1: 300 });
    const panned = await num(page, "sl");
    expect(panned).toBeLessThan(followed);
    // Right after the pan: a viewport event must not pull the grid back to the cursor.
    await visualViewportResize(page);
    await page.waitForTimeout(150);
    expect(await num(page, "sl")).toBe(panned);
    // After the window the same event follows again.
    await page.waitForTimeout(2100);
    await visualViewportResize(page);
    await expect.poll(() => num(page, "sl")).toBeGreaterThan(panned);
  });
});

// CONVNEED: the needs-you banner must stay above the panel's modal Sheet (the
// panel is portaled to body; an in-flow banner would sit behind its scrim).
test.describe("CONVNEED phone needs-you banner @phone", () => {
  test("the banner is visible, topmost and tappable above the terminal sheet", async ({ page }) => {
    const stats = (await openPhone(page, { total: 500, seedLines: 500, drive: true })) as Stats & {
      setBlocked(on: boolean, tool?: string): void;
    };
    stats.setBlocked(true, "Bash");
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    const banner = page.locator('[data-testid="needs-you"]');
    await expect(banner).toBeVisible({ timeout: 25_000 });
    await expect(banner).toBeInViewport();
    // PHONEMIN: the phone strip starts as one line; Show opens the whole text.
    const show = page.locator('[data-testid="needs-you-toggle"]');
    const box = (await show.boundingBox())!;
    expect(box.height).toBeGreaterThanOrEqual(44);
    // Hit-test the button centre: the topmost element must be the button itself.
    const top = await page.evaluate(({ x, y }) => {
      const el = document.elementFromPoint(x, y);
      return !!el?.closest('[data-testid="needs-you-toggle"]');
    }, { x: box.x + box.width / 2, y: box.y + box.height / 2 });
    expect(top).toBe(true);
    await show.tap();
    await expect(banner.locator('[data-testid="perm-says"]')).toBeVisible();
    await expect(show).toHaveText("Hide");
    // ASKBAR: no capture has a permission request, so nothing leads to the Conversation tab from here.
    await expect(page.locator('[data-testid="needs-you-jump"]')).toHaveCount(0);
  });
});

// PHIN2 - the key bar rides the proxy's WS input path (sticky Ctrl, typed /bg guard) while direct
// typing is on. Android Chrome only, like PHIN0; the pref is seeded the way PHIN0 seeds it.
test.describe("PHIN2 phone key bar over WS @phone", () => {
  const PROXY = "[data-kb-term-input]";
  const typed = (stats: Stats): string =>
    stats.inputs
      .map((f) => JSON.parse(f) as { t: string; data?: string })
      .filter((m) => m.t === "input")
      .map((m) => m.data ?? "")
      .join("");

  async function directBar(page: Page, harness?: string): Promise<{ stats: Stats; keysPosts: string[] }> {
    await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "1"));
    const keysPosts: string[] = [];
    page.on("request", (r) => {
      if (r.method() === "POST" && /\/api\/terms\/[^/]+\/(keys|enter)$/.test(new URL(r.url()).pathname)) keysPosts.push(r.url());
    });
    const stats = await openPhone(page, { total: 500, seedLines: 500, ...(harness ? { harness } : {}) });
    const vis = (await page.locator(".kb-term-phone__watch").boundingBox())!;
    await page.touchscreen.tap(vis.x + 60, vis.y + 60);
    await expect(page.locator(PROXY)).toBeFocused();
    return { stats, keysPosts };
  }

  test.beforeEach(({}, info) => {
    test.skip(info.project.name !== "chromium-pixel7", "Android Chrome only");
  });

  test("Ctrl latched on the bar turns the next soft-keyboard c into ^C, with no REST key call", async ({ page }) => {
    const { stats, keysPosts } = await directBar(page);
    const ctrl = page.locator('[data-testid="kb-drive-key-ctrl"]');
    await ctrl.tap();
    await expect(ctrl).toHaveAttribute("aria-pressed", "true");
    await page.keyboard.insertText("c");
    await expect.poll(() => typed(stats)).toBe("\x03");
    await expect(ctrl).toHaveAttribute("aria-pressed", "false");
    expect(keysPosts).toEqual([]);
  });

  test("Esc on the bar is a WS frame and the proxy keeps focus", async ({ page }) => {
    const { stats, keysPosts } = await directBar(page);
    await page.locator('[data-testid="kb-drive-key-Esc"]').tap();
    await expect.poll(() => typed(stats)).toBe("\x1b");
    await expect(page.locator(PROXY)).toBeFocused();
    expect(keysPosts).toEqual([]);
  });

  test("a typed /bg then Enter on claude asks first and sends no CR until confirmed", async ({ page }) => {
    const { stats } = await directBar(page, "claude");
    await page.keyboard.insertText("/bg");
    await expect.poll(() => typed(stats)).toBe("/bg");
    await page.keyboard.press("Enter");
    await expect(page.locator(".confirm__go")).toBeVisible();
    expect(typed(stats)).toBe("/bg");
    await page.locator(".confirm__go").click();
    await expect.poll(() => typed(stats)).toBe("/bg\r");
  });
});

// CMDSHEET - the phone Commands sheet. The Cmds key opens a floating, non-modal
// sheet above the key bar that lists the effective catalogue; a row goes through
// the palette's own send path (one paste, never an Enter) and the input proxy
// keeps focus the whole time. Android Chrome only (the IME behaviour of Android
// Firefox is a by-hand check).
test.describe("CMDSHEET phone commands @phone", () => {
  const PROXY = "[data-kb-term-input]";
  const WATCH = ".kb-term-phone__watch";

  test.beforeEach(async ({ page }, info) => {
    test.skip(info.project.name !== "chromium-pixel7", "Android Chrome only");
    await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "1"));
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = (await res.json()) as Record<string, unknown>;
      await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
    });
    await page.route("**/api/terms/commands", async (route) => {
      await route.fulfill({
        json: {
          rev: 1,
          harnesses: {
            claude: {
              groups: [
                {
                  id: "sheet-e2e",
                  label: "Sheet e2e",
                  origin: "default",
                  items: [{ id: "se-compact", kind: "command", label: "/sheet-compact", text: "/sheet-compact", mode: "paste", origin: "default" }],
                },
              ],
            },
          },
        },
      });
    });
  });

  const focusedIsProxy = (page: Page) => page.evaluate(() => document.activeElement?.hasAttribute("data-kb-term-input") ?? false);
  async function tapCentre(page: Page, sel: string): Promise<void> {
    const b = (await page.locator(sel).first().boundingBox())!;
    await page.touchscreen.tap(b.x + b.width / 2, b.y + b.height / 2);
  }

  test("opening the sheet keeps the proxy focused, rows are 44 px, and a row pastes once with no Enter", async ({ page }) => {
    const stats = (await openPhone(page, { total: 300, seedLines: 300, drive: true, harness: "claude" })) as DriveStats;
    const vis = (await page.locator(WATCH).boundingBox())!;
    await page.touchscreen.tap(vis.x + 60, vis.y + 60);
    await expect(page.locator(PROXY)).toBeFocused();
    const before = await page.locator(WATCH).boundingBox();

    // More with the soft keyboard up: the proxy keeps focus and nothing resizes (the panel is an overlay).
    await page.locator('[data-testid="kb-term-phone-more"]').tap();
    await expect(page.locator('[data-testid="kb-term-more-sheet"]')).toBeVisible();
    expect(await focusedIsProxy(page)).toBe(true);
    expect(await page.locator(WATCH).boundingBox()).toEqual(before);
    await page.locator('[data-testid="kb-term-more-commands"]').tap();
    await expect(page.locator('[data-testid="kb-drive-cmdsheet"]')).toBeVisible();
    expect(await focusedIsProxy(page)).toBe(true);
    // An overlay: the Watch pane did not move or resize.
    expect(await page.locator(WATCH).boundingBox()).toEqual(before);
    const row = page.locator('[data-testid="kb-cmdp-row"]').first();
    await expect(row).toContainText("/sheet-compact");
    expect((await row.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);

    await tapCentre(page, '[data-testid="kb-cmdp-row"]');
    await expect.poll(() => stats.drive.map((c) => c.op)).toEqual(["paste"]);
    expect(stats.drive[0].json).toMatchObject({ text: "/sheet-compact" });
    expect(stats.drive[0].json).not.toHaveProperty("enter");
    await expect(page.locator('[data-testid="kb-drive-cmdsheet"]')).toHaveCount(0);
    expect(await focusedIsProxy(page)).toBe(true);
  });

  test("at 915x412 the Watch pane keeps at least half the sheet with the commands sheet open", async ({ page }) => {
    await openAt(page, { width: 915, height: 412 }, { harness: "claude" });
    await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
    const share = async (): Promise<number> => {
      const sheet = (await page.locator("[data-kb-sheet]").first().boundingBox())!;
      const watch = (await page.locator(WATCH).first().boundingBox())!;
      return watch.height / sheet.height;
    };
    expect(await share()).toBeGreaterThanOrEqual(0.5);
    await tapMoreRow(page, "commands");
    const open = page.locator('[data-testid="kb-drive-cmdsheet"]');
    await expect(open).toBeVisible();
    expect(await share()).toBeGreaterThanOrEqual(0.5);
    const b = (await open.boundingBox())!;
    expect(b.height).toBeLessThanOrEqual(412 * 0.5 + 1);
    expect(b.y).toBeGreaterThanOrEqual(0);
  });
});
