import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";

// A terminal the reader opened stays open while another one is on screen: coming back shows the same
// screen at the same place, over the same connection, with no second seed. The transport is the fake tap
// (synthetic numbered lines); the terminal list is re-routed to carry several terminals whose grid a local
// attach holds, so nothing here takes it. CHROMIUM desktop only.

const IDS = [TERM_ID, "t-e2e-2", "t-e2e-3", "t-e2e-4", "t-e2e-5"];
const VIEW = "[data-kb-term]";

type Stats = { tickets: number; sockets: number; closes: number[] };

async function severalTerminals(page: Page): Promise<Stats> {
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 300 })) as Stats;
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const terms = IDS.map((id, i) => ({
      id,
      harness: "omp",
      cwd: "/synthetic/one",
      started_unix: 1760000000 + i,
      resume_sid: null,
      pane_pid: 1,
      cols: 120,
      rows: 40,
      bracket_paste_flag: false,
      pane_dead: false,
      exit_code: null,
      grid_owner: "local:1",
      conf_version: 1,
      anchor_pid: null,
      stale: false,
      session_id: null,
      state: "working",
      blocked: false,
    }));
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms }) });
  });
  // The hover preview of a mark reads the screen: not what this is about.
  await page.route("**/api/terms/*/read", (route) =>
    route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ text: "", truncated: false }) }),
  );
  return stats;
}

/** Where the terminal on screen stands, what its first visible row says, and the mark a test left on it. */
async function place(page: Page): Promise<{ y: number; base: number; top: string; mark: string | null; resets: string | null }> {
  return page.locator(VIEW).evaluate((el) => {
    const term = (el as unknown as {
      __kbTerm: {
        __mark?: string;
        buffer: { active: { viewportY: number; baseY: number; getLine(y: number): { translateToString(trim: boolean): string } | undefined } };
      };
    }).__kbTerm;
    const buf = term.buffer.active;
    return {
      y: buf.viewportY,
      base: buf.baseY,
      top: buf.getLine(buf.viewportY)?.translateToString(true) ?? "",
      mark: term.__mark ?? null,
      resets: el.getAttribute("data-kb-term-resets"),
    };
  });
}

async function live(page: Page): Promise<void> {
  await expect(page.locator(VIEW)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  // The panel puts the instance on its host just after it shows it.
  await page.waitForFunction((sel) => {
    const el = document.querySelector(sel);
    return el !== null && "__kbTerm" in el && el.__kbTerm !== undefined;
  }, VIEW);
  await expect.poll(async () => (await place(page)).base, { timeout: 30_000 }).toBeGreaterThan(200);
}

async function switchTo(page: Page, id: string): Promise<void> {
  await page.locator(`[data-testid="hub-rail-mark"][data-term="${id}"]`).click();
  await expect(page).toHaveURL(new RegExp(`/terminals/${id}$`));
  await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-term", id);
}

test.describe("terminals stay open", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("scroll A up, look at B, come back to A: the same terminal at the same place, no second seed, no new connection", async ({ page }) => {
    const stats = await severalTerminals(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await live(page);
    await awaitFitSettled(page);
    await page.locator(VIEW).evaluate((el) => {
      const term = (el as unknown as { __kbTerm: { __mark?: string; scrollLines(n: number): void } }).__kbTerm;
      term.__mark = "A";
      term.scrollLines(-120);
    });
    const left = await place(page);
    expect(left.y).toBe(left.base - 120);
    expect(left.top).toMatch(/^L\d{6}$/);
    expect(left.resets).toBe("1");

    await switchTo(page, IDS[1]);
    await live(page);
    expect((await place(page)).mark).toBeNull();
    expect(stats.sockets).toBe(2);

    for (let i = 0; i < 3; i += 1) {
      await switchTo(page, TERM_ID);
      await live(page);
      await expect.poll(() => place(page)).toEqual(left);
      await expect(page.locator('[data-testid="kb-term-overlay"]')).toHaveCount(0);
      await expect(page.locator('[data-testid="kb-term-jump"]')).toBeVisible();
      await switchTo(page, IDS[1]);
      await live(page);
    }
    expect(stats.sockets, "no switch back opened a connection").toBe(2);
    expect(stats.tickets).toBe(2);
    expect(stats.closes).toEqual([]);
  });

  test("the connections of terminals nobody looks at are bounded, and Close gives one back", async ({ page }) => {
    const stats = await severalTerminals(page);
    const open = (): number => stats.sockets - stats.closes.length;
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await live(page);
    for (const id of IDS.slice(1)) {
      await switchTo(page, id);
      await live(page);
    }
    // The one on screen and the three before it.
    await expect.poll(open).toBe(4);
    expect(stats.sockets).toBe(IDS.length);

    // The first one lost its connection, not its screen: it is resumed, not seeded again.
    await switchTo(page, TERM_ID);
    await live(page);
    expect((await place(page)).resets).toBe("1");
    await expect.poll(() => stats.sockets).toBe(IDS.length + 1);
    await expect.poll(open).toBe(4);

    await page.locator('[data-testid="kb-term-close"]').click();
    await expect(page.locator(VIEW)).toHaveCount(0);
    await expect.poll(open).toBe(3);
  });
});
