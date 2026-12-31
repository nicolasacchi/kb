import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { pressTermMoreRow } from "./fixtures/term-more";

// Room for the terminal: while it would have fewer than 80 columns the open side panels are shown shrunk, the
// right one first, and come back with room again. The stored choices never change by it, a panel opened by a
// click stays, and the grid follows once. At the default text size both panels fit from a 1320 px window; a
// shrunk one comes back from 1352. CHROMIUM desktop only, over the fake tap.

type Stats = { drive: { op: string; json: { cols: number; rows: number } }[] };
type Shown = "open" | "mini" | "closed";

const LIST_KEY = "kb-term-switch-open";
const field = '[data-testid="board-answer-input"]';

const takes = (stats: Stats): number => stats.drive.filter((c) => c.op === "take-size").length;

async function expectShown(page: Page, list: "open" | "mini", panels: Shown): Promise<void> {
  await expect(page.locator('[data-testid="hub-frame"]')).toHaveAttribute("data-open", list === "open" ? "1" : "0");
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

/** Both panels chosen open, the web free to take the grid. */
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
  page.evaluate(() => ["kb-term-switch-open", "kb-term-rail-open", "kb-term-rail-mini"].map((k) => window.localStorage.getItem(k)));

test.describe("Room for the terminal beside its side panels", () => {
  test("a narrow window shrinks both panels and a wide one brings them back, one take each, and stores nothing", async ({ page }) => {
    const stats = await open(page, 1600);
    await goto(page, stats);
    await expectShown(page, "open", "open");
    const before = takes(stats);

    await page.setViewportSize({ width: 1000, height: 800 });
    await expectShown(page, "mini", "mini");
    await atRest(page, stats);
    expect(takes(stats)).toBe(before + 1);
    expect(stats.drive.filter((c) => c.op === "take-size").at(-1)!.json.cols).toBeGreaterThanOrEqual(80);
    expect(await storedChoices(page)).toEqual(["1", null, null]);

    await page.setViewportSize({ width: 1600, height: 800 });
    await expectShown(page, "open", "open");
    await atRest(page, stats);
    expect(takes(stats)).toBe(before + 2);
    expect(await storedChoices(page)).toEqual(["1", null, null]);
  });

  test("a panel opened by a click in a narrow window opens, takes once, and stays until the window is narrower", async ({ page }) => {
    const stats = await open(page, 1100);
    await goto(page, stats);
    await expectShown(page, "open", "mini");
    const before = takes(stats);

    await page.locator('[data-testid="term-rail-expand"]').click();
    // The list gives the room for it.
    await expectShown(page, "mini", "open");
    await expect(page.locator('[data-testid="term-rail-shrink"]')).toBeFocused();
    await atRest(page, stats);
    expect(takes(stats)).toBe(before + 1);

    await page.setViewportSize({ width: 1090, height: 800 });
    await expectShown(page, "open", "mini");
    // The focus was on Shrink panels: it is on the control that opens them again.
    await expect(page.locator('[data-testid="term-rail-expand"]')).toBeFocused();
  });

  test("an edge dragged back and forth over the limit shrinks the panel once", async ({ page }) => {
    const stats = await open(page, 1400);
    await goto(page, stats);
    await expectShown(page, "open", "open");
    await page.evaluate(() => {
      const seen: (string | null)[] = [];
      (window as unknown as { __modes: (string | null)[] }).__modes = seen;
      const shell = document.querySelector('[data-testid="term-shell"]')!;
      new MutationObserver(() => seen.push(shell.getAttribute("data-rail"))).observe(shell, { attributes: true, attributeFilter: ["data-rail"] });
    });
    const modes = (): Promise<(string | null)[]> => page.evaluate(() => (window as unknown as { __modes: (string | null)[] }).__modes);

    // Both sides of 1320, and short of the 1352 a shrunk panel waits for: however slow the moves are, it never returns.
    for (let i = 0; i < 24; i += 1) {
      await page.setViewportSize({ width: i % 2 ? 1335 : 1290, height: 800 });
      await page.waitForTimeout(20);
    }
    await atRest(page, stats);
    expect(await modes()).toEqual(["mini"]);
    await expectShown(page, "open", "mini");

    await page.setViewportSize({ width: 1370, height: 800 });
    await expectShown(page, "open", "open");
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
    await expectShown(page, "open", "open");

    await page.locator('[data-testid="kb-term-fullscreen"]').click();
    await expect(page.locator("[data-kb-pane][data-kb-cover]")).toHaveCount(0);
    await expectShown(page, "mini", "mini");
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
    await expectShown(page, "open", "open");
    await expect(page.locator('[data-testid="hub-frame"]')).toBeInViewport();
    await atRest(page, stats);

    await page.keyboard.press("Shift+F11");
    await expect(cover).toHaveCount(1);
    await page.keyboard.press("Shift+F11");
    await expect(cover).toHaveCount(0);
    expect(await browserFull()).toBe(true);
    await expectShown(page, "open", "open");

    await page.keyboard.press("Control+Shift+F11");
    await expect.poll(browserFull).toBe(false);
    await expectShown(page, "open", "open");
  });

  test("an answer being written on the Board keeps the panel open; it shrinks at the next resize after that, and the text is back with it", async ({ page }) => {
    await page.addInitScript(() => window.localStorage.setItem("kb-term-rail-tab", "board"));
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
    await page.locator('[data-testid="board-ask"] [data-act="answer"]').click();
    await page.locator(field).fill("half an answer");
    await page.setViewportSize({ width: 1000, height: 800 });
    await expectShown(page, "mini", "open");
    await atRest(page, stats);
    await expectShown(page, "mini", "open");
    await expect(page.locator(field)).toBeFocused();
    await expect(page.locator(field)).toHaveValue("half an answer");

    // The focus is somewhere else: the panel gives way, and the form is there again when it is back.
    await page.locator('[data-testid="hub-switch-toggle"]').focus();
    await page.setViewportSize({ width: 990, height: 800 });
    await expectShown(page, "mini", "mini");
    await page.locator('[data-testid="term-rail-expand"]').click();
    await expect(page.locator(field)).toHaveValue("half an answer");
    await expect(page.locator('[data-testid="term-rail-shrink"]')).toBeFocused();
    await page.locator('[data-testid="board-answer-cancel"]').click();
    await expect(page.locator(field)).toHaveCount(0);
  });
});
