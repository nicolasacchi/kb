import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { openTermMore, pressTermMoreRow, TERM_MORE_MENU } from "./fixtures/term-more";

// GRIDFOLLOW - the terminal's text size and the grid that follows the window, on the desktop panel.
//   text size  Smaller / Larger in the title bar (and as More rows): the readout moves at once and
//              ONE take goes out once the clicks have stopped; a refused take puts the size back; a
//              size chosen in another tab moves the readout and takes nothing;
//   follow     the grid is fitted to the window once when the terminal is opened, and once more per
//              change of its box (the side panel, the window); never when a local attach holds it, and
//              never when the list, read again for the change, cannot say who does (a stale row).
// The fake tap records every `take-size` (`stats.drive`) and follows it the way the runner does
// (`followTakes`: the row and the stream move to the size taken), so what is pinned here is WHAT IS ASKED
// and how often. The real pty is the stack lane's (spa-terminal-stack.spec.ts, T4). CHROMIUM desktop only.

interface Stats {
  drive: Array<{ op: string; json: { cols?: number; rows?: number } | null }>;
  replyDrive(op: string, status: number, body?: unknown): void;
  /** List reads answered so far. */
  listReads: number;
  /** What the list says of the terminal from the next read on, over the grid it has; null = the truth again. */
  listRow(patch: Record<string, unknown> | null): void;
}

const HOST = "[data-kb-term]";
const DOWN = '[data-testid="kb-term-bar-fontDown"]';
const UP = '[data-testid="kb-term-bar-fontUp"]';
const FONT_KEY = "kb-term-font";
/** Longer than the pause after the last click (250 ms) plus a round trip to the fake. */
const SETTLE_MS = 900;

const takes = (s: Stats) => s.drive.filter((c) => c.op === "take-size").map((c) => `${c.json?.cols}x${c.json?.rows}`);
const stored = (page: Page): Promise<string | null> => page.evaluate((k) => window.localStorage.getItem(k), FONT_KEY);

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

/**
 * Open the fake terminal. `held`: a local attach holds the grid, so opening it takes nothing and every
 * take seen is the text size's own. Otherwise the grid is free and the open itself sends one.
 */
async function open(page: Page, o: { held?: boolean; shell?: boolean; font?: number } = {}): Promise<Stats> {
  if (o.font !== undefined) {
    await page.addInitScript(
      ([k, v]) => {
        if (window.sessionStorage.getItem("kb-e2e-font-seeded") === null) {
          window.sessionStorage.setItem("kb-e2e-font-seeded", "1");
          window.localStorage.setItem(k, v);
        }
      },
      [FONT_KEY, String(o.font)] as const,
    );
  }
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 100,
    drive: true,
    followTakes: true,
    harness: "claude",
    gridOwner: o.held ? "local:1" : null,
  })) as unknown as Stats;
  await admit(page);
  await page.goto(`${BASE}/${o.shell ? "terminals" : "term"}/${TERM_ID}`);
  await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await awaitFitSettled(page);
  return stats;
}

/**
 * Wait until the page has stopped reading the list. A grid change reads it once more 300 ms later, and every
 * take reads it again, so at rest no take is on its way either.
 */
async function listAtRest(s: Stats): Promise<void> {
  let seen = -1;
  await expect
    .poll(
      () => {
        const same = s.listReads === seen;
        seen = s.listReads;
        return same;
      },
      { message: "the terminals list is still being read", intervals: [500], timeout: 15_000 },
    )
    .toBe(true);
}

test.describe("GRIDFOLLOW the terminal's text size, desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test("three quick clicks of Larger text move the readout at once and send ONE take, for fewer columns; the size is stored once it is taken", async ({ page }) => {
    // The side panel is the strip already: at 18 px an open one would give the terminal its room, and the grid follow that.
    await page.addInitScript(() => window.localStorage.setItem("kb-term-rail-mini", "1"));
    const stats = await open(page, { held: true });
    await page.waitForTimeout(SETTLE_MS);
    expect(takes(stats), "opening a terminal a local attach holds takes nothing").toEqual([]);
    await expect(page.locator(UP)).toHaveAttribute("title", "Larger text, now 14 px");
    await expect(page.locator(DOWN)).toHaveAttribute("title", "Smaller text, now 14 px");

    // One step: one take, the grid the window holds at 15 px.
    await page.locator(UP).click();
    await expect(page.locator(UP)).toHaveAttribute("title", "Larger text, now 15 px");
    await expect.poll(() => takes(stats).length).toBe(1);
    await expect.poll(() => stored(page)).toBe("15");

    // Three clicks in a row: the readout follows each, the grid is asked for once.
    for (let i = 0; i < 3; i += 1) await page.locator(UP).click();
    await expect(page.locator(UP)).toHaveAttribute("title", "Larger text, now 18 px");
    await expect.poll(() => takes(stats).length).toBe(2);
    await page.waitForTimeout(SETTLE_MS);
    expect(takes(stats), "one take per burst of clicks").toHaveLength(2);
    await expect.poll(() => stored(page)).toBe("18");
    const [at15, at18] = stats.drive.filter((c) => c.op === "take-size").map((c) => c.json!);
    expect(at18.cols!, `15 px asked ${JSON.stringify(at15)}, 18 px asked ${JSON.stringify(at18)}`).toBeLessThan(at15.cols!);
    expect(at18.rows!).toBeLessThan(at15.rows!);

    // Back down: a smaller text is a larger grid.
    await page.locator(DOWN).click();
    await expect(page.locator(DOWN)).toHaveAttribute("title", "Smaller text, now 17 px");
    await expect.poll(() => takes(stats).length).toBe(3);
    expect(stats.drive.filter((c) => c.op === "take-size")[2].json!.cols!).toBeGreaterThan(at18.cols!);
  });

  test("the ends: Larger is disabled at 24 px and Smaller at 9 px", async ({ page }) => {
    await open(page, { held: true, font: 24 });
    await expect(page.locator(UP)).toBeDisabled();
    await expect(page.locator(DOWN)).toBeEnabled();
    await expect(page.locator(DOWN)).toHaveAttribute("title", "Smaller text, now 24 px");
    await page.evaluate((k) => window.localStorage.setItem(k, "9"), FONT_KEY);
    await page.reload();
    await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await expect(page.locator(DOWN)).toBeDisabled();
    await expect(page.locator(UP)).toBeEnabled();
  });

  test("a refused take puts the size back: the readout returns and nothing is stored", async ({ page }) => {
    const stats = await open(page, { held: true });
    stats.replyDrive("take-size", 409, { type: "about:blank", title: "grid owned", status: 409, code: "grid-owned" });
    await page.locator(UP).click();
    await expect(page.locator(UP)).toHaveAttribute("title", "Larger text, now 15 px");
    await expect.poll(() => takes(stats).length).toBe(1);
    await expect(page.locator(UP)).toHaveAttribute("title", "Larger text, now 14 px", { timeout: 10_000 });
    expect(await stored(page)).not.toBe("15");
  });

  test("the More menu has the same two steps, and Default text size only while the size is not the default", async ({ page }) => {
    const stats = await open(page, { held: true });
    await openTermMore(page);
    await expect(page.locator(`${TERM_MORE_MENU} [data-testid="kb-term-more-font-up"]`)).toBeVisible();
    await expect(page.locator(`${TERM_MORE_MENU} [data-testid="kb-term-more-font-down"]`)).toBeVisible();
    await expect(page.locator(`${TERM_MORE_MENU} [data-testid="kb-term-more-font-reset"]`)).toHaveCount(0);
    await pressTermMoreRow(page, "kb-term-more-font-up");
    await expect(page.locator(UP)).toHaveAttribute("title", "Larger text, now 15 px");
    await expect.poll(() => takes(stats).length).toBe(1);
    await expect.poll(() => stored(page)).toBe("15");
    await pressTermMoreRow(page, "kb-term-more-font-reset");
    await expect(page.locator(UP)).toHaveAttribute("title", "Larger text, now 14 px");
    await expect.poll(() => takes(stats).length).toBe(2);
    await page.waitForTimeout(SETTLE_MS);
    await openTermMore(page);
    await expect(page.locator(`${TERM_MORE_MENU} [data-testid="kb-term-more-font-reset"]`)).toHaveCount(0);
  });

  test("a size chosen in another tab moves the readout here and takes nothing", async ({ page, context }) => {
    const stats = await open(page, { held: true });
    const other = await context.newPage();
    try {
      await other.goto(`${BASE}/`);
      await other.evaluate((k) => window.localStorage.setItem(k, "18"), FONT_KEY);
    } finally {
      await other.close();
    }
    await expect(page.locator(UP)).toHaveAttribute("title", "Larger text, now 18 px", { timeout: 10_000 });
    await page.waitForTimeout(SETTLE_MS);
    expect(takes(stats), "another tab's choice is not this window's take").toEqual([]);
  });
});

test.describe("GRIDFOLLOW the grid follows the window, desktop shell 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test("a free grid: opening takes once; hiding the side panel, showing it and resizing the window take exactly once each", async ({ page }) => {
    const stats = await open(page, { shell: true });
    await expect.poll(() => takes(stats).length, { timeout: 15_000 }).toBe(1);
    await page.waitForTimeout(SETTLE_MS);
    expect(takes(stats), "one take for the open, never two").toHaveLength(1);

    const gestures: Array<[string, () => Promise<void>]> = [
      ["hiding the side panel", () => page.locator('[data-testid="term-rail-toggle"]').click()],
      ["showing the side panel", () => page.locator('[data-testid="term-rail-toggle"]').click()],
      ["a narrower window", () => page.setViewportSize({ width: 1100, height: 720 })],
      ["a shorter window", () => page.setViewportSize({ width: 1100, height: 640 })],
    ];
    for (const [what, act] of gestures) {
      const before = takes(stats).length;
      await act();
      await awaitFitSettled(page);
      await page.waitForTimeout(SETTLE_MS);
      await expect.poll(() => takes(stats).length - before, { message: `${what}: ${JSON.stringify(takes(stats))}`, timeout: 10_000 }).toBe(1);
      await awaitFitSettled(page);
      await page.waitForTimeout(SETTLE_MS);
      expect(takes(stats).length - before, `${what}, one take and no second: ${JSON.stringify(takes(stats))}`).toBe(1);
    }
    // Each take asked for another grid than the one before it: the box really changed every time.
    const asked = takes(stats);
    expect(asked.filter((t, i) => i > 0 && t === asked[i - 1]), JSON.stringify(asked)).toEqual([]);
    expect(stats.drive.filter((c) => c.op !== "take-size").map((c) => c.op), "nothing but take-size").toEqual([]);
  });

  test("a grid a local attach holds: the open, the side panel and the window take nothing", async ({ page }) => {
    const stats = await open(page, { shell: true, held: true });
    await page.locator('[data-testid="term-rail-toggle"]').click();
    await awaitFitSettled(page);
    await page.setViewportSize({ width: 1100, height: 640 });
    await awaitFitSettled(page);
    await page.locator('[data-testid="term-rail-toggle"]').click();
    await awaitFitSettled(page);
    await page.waitForTimeout(SETTLE_MS * 2);
    expect(stats.drive.map((c) => c.op)).toEqual([]);
    await expect(page.locator('[data-testid="kb-term-grid"]')).toContainText("local attach");
  });

  // The owner can change behind this window's back at the same size: no stream event says so. The list is read
  // again for the window's resize, and what THAT answer says decides, not this window's own last take.
  const ANSWERS: Array<{ what: string; row: Record<string, unknown>; reads: number; chip: string | null }> = [
    { what: "a local attach owns the grid now", row: { grid_owner: "local:9" }, reads: 1, chip: "local attach" },
    // One stale answer is shown as the row before it and read once more by itself: both answers are waited for,
    // so the second one is not a late cause of a take either.
    { what: "the terminal did not answer (a stale row of the same size)", row: { grid_owner: null, stale: true }, reads: 2, chip: null },
  ];
  for (const { what, row, reads, chip } of ANSWERS) {
    test(`the web's own grid, but the list read for a window resize says ${what}: nothing is taken; the next resize, answered clearly, takes once`, async ({ page }) => {
      const stats = await open(page, { shell: true });
      const readout = page.locator('[data-testid="kb-term-grid"]');
      await expect.poll(() => takes(stats).length, { timeout: 15_000 }).toBe(1);
      const opened = stats.drive[0].json!;
      await expect(readout).toContainText(`${opened.cols}x${opened.rows} · web`);
      await awaitFitSettled(page);
      await listAtRest(stats);

      stats.listRow(row);
      const before = stats.listReads;
      await page.setViewportSize({ width: 1100, height: 720 });
      await expect.poll(() => stats.listReads - before, { message: "the resize reads the list again", timeout: 15_000 }).toBeGreaterThanOrEqual(reads);
      if (chip !== null) await expect(readout).toContainText(`${opened.cols}x${opened.rows} · ${chip}`);
      await awaitFitSettled(page);
      await listAtRest(stats);
      expect(takes(stats), "only the take of the open").toHaveLength(1);

      // A shorter window asks for fewer rows, so its take cannot be taken for a late one of the resize before.
      stats.listRow(null);
      await page.setViewportSize({ width: 1100, height: 600 });
      await expect
        .poll(() => stats.drive.filter((c) => c.op === "take-size" && c.json!.rows! < opened.rows!).length, { message: JSON.stringify(takes(stats)), timeout: 15_000 })
        .toBe(1);
      expect(takes(stats), "the open and the last resize, nothing for the one between").toHaveLength(2);
      expect(stats.drive.filter((c) => c.op !== "take-size").map((c) => c.op)).toEqual([]);
    });
  }
});
