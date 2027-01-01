import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { pressTermMoreRow } from "./fixtures/term-more";

// Room for the terminal: while it would have fewer than 80 columns the sides give way, first the right panel (its
// strip), then the left column (medium, then small), and come back with room again. The stored choices never change
// by it, a panel opened by a click stays, and the grid follows once. At the default text size the large column and
// the open panel fit from a 1280 px window; a shrunk panel comes back from 1312, and beside its strip the large
// column fits from 984. CHROMIUM desktop only, over the fake tap.

type Stats = { drive: { op: string; json: { cols: number; rows: number } }[] };
type Shown = "open" | "mini" | "closed";
/** The left column's three sizes, as the step the frame shows. */
const LEVEL = { small: "1", medium: "4", large: "6" } as const;

const LIST_KEY = "kb-term-switch-open";
const field = '[data-testid="now-q-field"]';

const takes = (stats: Stats): number => stats.drive.filter((c) => c.op === "take-size").length;

async function expectShown(page: Page, column: keyof typeof LEVEL, panels: Shown): Promise<void> {
  await expect(page.locator('[data-testid="hub-frame"]')).toHaveAttribute("data-level", LEVEL[column]);
  await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-rail", panels);
}

/** The font is fitted and no take went out for a second: more than every wait between a gesture and its take. */
async function atRest(page: Page, stats: Stats): Promise<void> {
  await expect(async () => {
    const before = takes(stats);
    await page.waitForTimeout(1000);
    expect(takes(stats)).toBe(before);
  }).toPass({ timeout: 20_000 });
  await awaitFitSettled(page);
}

/** The column large and the panels open, the web free to take the grid. */
async function open(page: Page, width: number, extra: Record<string, unknown> = {}): Promise<Stats> {
  await page.setViewportSize({ width, height: 800 });
  await page.addInitScript((key) => {
    if (window.localStorage.getItem(key) === null) window.localStorage.setItem(key, "1");
  }, LIST_KEY);
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true, followTakes: true, gridOwner: null, ...extra })) as Stats;
  return stats;
}

async function goto(page: Page, stats: Stats): Promise<void> {
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await atRest(page, stats);
}

const storedChoices = (page: Page): Promise<(string | null)[]> =>
  page.evaluate(() => ["kb-term-switch-open", "kb-term-column-px", "kb-term-rail-open", "kb-term-rail-mini"].map((k) => window.localStorage.getItem(k)));

test.describe("Room for the terminal beside its side panels", () => {
  test("a narrow window shrinks the right panel, then the column, and a wide one brings them back, one take each, and stores nothing", async ({ page }) => {
    const stats = await open(page, 1600);
    await goto(page, stats);
    await expectShown(page, "large", "open");
    const before = takes(stats);

    let taken = before;
    for (const [width, column] of [[1000, "large"], [960, "medium"], [880, "small"]] as const) {
      await page.setViewportSize({ width, height: 800 });
      await expectShown(page, column, "mini");
      await atRest(page, stats);
      taken += 1;
      expect(takes(stats), `one take at ${width}`).toBe(taken);
      expect(stats.drive.filter((c) => c.op === "take-size").at(-1)!.json.cols).toBeGreaterThanOrEqual(80);
      expect(await storedChoices(page)).toEqual(["1", null, null, null]);
    }

    await page.setViewportSize({ width: 1600, height: 800 });
    await expectShown(page, "large", "open");
    await atRest(page, stats);
    expect(takes(stats)).toBe(taken + 1);
    expect(await storedChoices(page)).toEqual(["1", null, null, null]);
  });

  test("a panel opened by a click in a narrow window opens, takes once, and stays until the window is narrower", async ({ page }) => {
    const stats = await open(page, 1100);
    await goto(page, stats);
    await expectShown(page, "large", "mini");
    const before = takes(stats);

    await page.locator('[data-testid="term-rail-expand"]').click();
    // The column gives what room it has for it.
    await expectShown(page, "small", "open");
    await expect(page.locator('[data-testid="term-rail-shrink"]')).toBeFocused();
    await atRest(page, stats);
    expect(takes(stats)).toBe(before + 1);

    await page.setViewportSize({ width: 1090, height: 800 });
    await expectShown(page, "large", "mini");
    // The focus was on Shrink panels: it is on the control that opens them again.
    await expect(page.locator('[data-testid="term-rail-expand"]')).toBeFocused();
  });

  test("an edge dragged back and forth over the limit shrinks the panel once", async ({ page }) => {
    const stats = await open(page, 1400);
    await goto(page, stats);
    await expectShown(page, "large", "open");
    await page.evaluate(() => {
      const seen: (string | null)[] = [];
      (window as unknown as { __modes: (string | null)[] }).__modes = seen;
      const shell = document.querySelector('[data-testid="term-shell"]')!;
      new MutationObserver(() => seen.push(shell.getAttribute("data-rail"))).observe(shell, { attributes: true, attributeFilter: ["data-rail"] });
    });
    const modes = (): Promise<(string | null)[]> => page.evaluate(() => (window as unknown as { __modes: (string | null)[] }).__modes);

    // Both sides of 1280, and short of the 1312 a shrunk panel waits for: however slow the moves are, it never returns.
    for (let i = 0; i < 24; i += 1) {
      await page.setViewportSize({ width: i % 2 ? 1297 : 1250, height: 800 });
      await page.waitForTimeout(20);
    }
    await atRest(page, stats);
    expect(await modes()).toEqual(["mini"]);
    await expectShown(page, "large", "mini");

    await page.setViewportSize({ width: 1330, height: 800 });
    await expectShown(page, "large", "open");
    expect(await modes()).toEqual(["mini", "open"]);
  });

  test("in full screen nothing changes; leaving it decides for the window there is", async ({ page }) => {
    // Without Keyboard Lock the page never asks for the browser's full screen: the pane covers it by CSS.
    await page.addInitScript(() => Object.defineProperty(navigator, "keyboard", { value: undefined, configurable: true }));
    const stats = await open(page, 1600);
    await goto(page, stats);
    await pressTermMoreRow(page, "kb-term-more-fullscreen");
    await expect(page.locator("[data-kb-pane][data-kb-cover]")).toHaveCount(1);
    await atRest(page, stats);

    await page.setViewportSize({ width: 1000, height: 800 });
    await atRest(page, stats);
    await expectShown(page, "large", "open");

    await page.locator('[data-testid="kb-term-fullscreen"]').click();
    await expect(page.locator("[data-kb-pane][data-kb-cover]")).toHaveCount(0);
    await expectShown(page, "large", "mini");
  });

  test("the whole page in full screen keeps both side panels; the terminal comes over it and gives it back", async ({ page }) => {
    // Escape can be held here, whatever this Chromium's own Keyboard Lock says.
    await page.addInitScript(() => Object.defineProperty(navigator, "keyboard", { value: { lock: async () => {}, unlock: () => {} }, configurable: true }));
    const stats = await open(page, 1600);
    await goto(page, stats);
    const cover = page.locator("[data-kb-cover]");
    const browserFull = (): Promise<boolean> => page.evaluate(() => document.fullscreenElement === document.documentElement);

    await pressTermMoreRow(page, "kb-term-more-fullscreen-whole");
    await expect.poll(browserFull).toBe(true);
    await expect(cover).toHaveCount(0);
    await expectShown(page, "large", "open");
    await expect(page.locator('[data-testid="hub-frame"]')).toBeInViewport();
    await atRest(page, stats);

    await page.keyboard.press("Shift+F11");
    await expect(cover).toHaveCount(1);
    await page.keyboard.press("Shift+F11");
    await expect(cover).toHaveCount(0);
    expect(await browserFull()).toBe(true);
    await expectShown(page, "large", "open");

    await page.keyboard.press("Control+Shift+F11");
    await expect.poll(browserFull).toBe(false);
    await expectShown(page, "large", "open");
  });

  test("an answer being written in Now keeps the panel open; it shrinks at the next resize after that, and the text is back with it", async ({ page }) => {
    await page.addInitScript(() => window.localStorage.setItem("kb-term-rail-tab", "now"));
    const stats = await open(page, 1600, { project: "demo" });
    await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-room.html", project_slug: "demo" }),
      }),
    );
    const ask = {
      seq: 4,
      id: "p4",
      kind: "ask",
      line: "synthetic question for the operator",
      to: "you",
      answers: 0,
      who: { origin: "agent", harness: "claude", session_short: "zzzz", tag: "claude/zzzz" },
      age_secs: 240,
      tier: "whole",
      marks: 0,
      pinned: false,
      contested: false,
      body: null,
      marks_by: [],
      has_sketch: false,
    };
    await page.route(/\/api\/slates\/demo\?view=board/, (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          slug: "demo",
          head_seq: 7,
          topics: [],
          folded_found_idea: 0,
          sections: { now: [], warn: [], hand: [], ask: [ask], take: [], found_idea: [], tried: [] },
        }),
      }),
    );
    await goto(page, stats);
    await page.locator('[data-testid="now-q-write"]').click();
    await page.locator(field).fill("half an answer");
    await page.setViewportSize({ width: 1000, height: 800 });
    await expectShown(page, "small", "open");
    await atRest(page, stats);
    await expectShown(page, "small", "open");
    await expect(page.locator(field)).toBeFocused();
    await expect(page.locator(field)).toHaveValue("half an answer");

    // The focus is somewhere else: the panel gives way, and the form is there again when it is back.
    await page.locator('[data-testid="hub-switch-toggle"]').focus();
    await page.setViewportSize({ width: 990, height: 800 });
    await expectShown(page, "medium", "mini");
    await page.locator('[data-testid="term-rail-expand"]').click();
    await expect(page.locator(field)).toHaveValue("half an answer");
    await expect(page.locator('[data-testid="term-rail-shrink"]')).toBeFocused();
    await page.locator('[data-testid="now-q-cancel"]').click();
    await expect(page.locator(field)).toHaveCount(0);
  });
});
