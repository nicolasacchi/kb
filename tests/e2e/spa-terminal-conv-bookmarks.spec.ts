import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { convFindBlock } from "./conv-find-stub";
import { SETTLE, boxesOf } from "./fixtures/boxes";

// CONV2 - the compact two-row Conversation header and the browser-local turn
// bookmarks. The daemon's view and session-detail routes are mocked with a stub
// that mirrors the server's windowing over synthetic turns. Bookmarks are
// browser-local: starring makes no request and stores only turn ids. CHROMIUM.

const SCROLL = '[data-testid="conv-scroll"]';
const ROW = '[data-testid="conv-row"]';
const KEY = `kb-term-conv-bookmarks:${SID}`;
const turnId = (i: number): string => `t-${i.toString(16).padStart(12, "0")}`;

interface Turn {
  n: number;
  id: string;
  ts: null;
  prompt: string;
  answer: string;
  asks: never[];
  commits: never[];
  files_touched: number;
  errors: number;
  subagents: { n: number; errors: number };
}

function turns(count: number): Turn[] {
  return Array.from({ length: count }, (_, k) => {
    const i = k + 1;
    return {
      n: 3 * i,
      id: turnId(i),
      ts: null,
      prompt: `synthetic prompt ${i}`,
      answer: `synthetic answer ${i}`,
      asks: [],
      commits: [],
      files_touched: 0,
      errors: 0,
      subagents: { n: 0, errors: 0 },
    };
  });
}

function windowOf(all: Turn[], gen: string, from: number | null, limit: number) {
  const lim = Math.min(200, Math.max(1, limit));
  let start: number;
  let end: number;
  if (from !== null) {
    start = all.findIndex((r) => r.n >= from);
    if (start < 0) start = all.length;
    end = Math.min(start + lim, all.length);
  } else {
    start = Math.max(0, all.length - lim);
    end = all.length;
  }
  const next = from !== null ? (all[end]?.n ?? null) : start > 0 ? (all[Math.max(0, start - lim)]?.n ?? null) : null;
  const rows = all.slice(start, end);
  return { total: all.length, from: rows[0]?.n ?? null, next_cursor: next, capture_gen: gen, rows };
}

async function mockDaemon(page: Page, all: Turn[]): Promise<void> {
  const gen = `${Math.floor(Date.now() / 1000)}-${all.length}`;
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    const url = new URL(route.request().url());
    if (url.searchParams.get("fields") !== "conversation") return route.fallback();
    const fromRaw = url.searchParams.get("conv_from");
    const from = fromRaw === null ? null : Number(fromRaw);
    const limit = Number(url.searchParams.get("conv_limit") ?? "100");
    const find = convFindBlock(all, url.searchParams.get("conv_q"), url.searchParams.get("conv_q_in"));
    const unchanged = find === undefined && from === null && url.searchParams.get("conv_gen") === gen;
    const w = windowOf(all, gen, from, limit);
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        grammar: "session-view/1",
        session_id: SID,
        kb: "mem",
        artifact_id: "synthetic",
        turns_total: all.length,
        conversation: { schema: "conversation/1", ...w, unchanged, rows: unchanged ? [] : w.rows, ...(find ? { find } : {}) },
      }),
    });
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-conv-bookmarks.html" }),
    }),
  );
}

async function box(page: Page, sel: string) {
  const b = await page.locator(sel).first().boundingBox();
  expect(b, `${sel} has a box`).not.toBeNull();
  return b as { x: number; y: number; width: number; height: number };
}

test.describe("CONV2 desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("two header rows: the first turn sits within 150 px of the tab strip; search expands in place", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await mockDaemon(page, turns(150));
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-conversation"]').click();
    await expect(page.locator(ROW).first()).toBeVisible({ timeout: 20_000 });

    await expect(async () => {
      const { tab, first } = await boxesOf(page, { tab: '[data-testid="term-tab-conversation"]', first: ROW }, { first: true });
      expect(first.y - (tab.y + tab.height), "first row below the tab strip").toBeLessThanOrEqual(150);
    }).toPass(SETTLE);

    await expect(page.locator('[data-testid="conv-search"]')).toHaveCount(0);
    await page.locator('[data-testid="conv-search-toggle"]').click();
    await expect(page.locator('[data-testid="conv-search"]')).toBeVisible();
    await page.locator('[data-testid="conv-search"]').fill("prompt 120");
    await expect(page.locator('[data-testid="conv-search-count"]')).toHaveText("1 of 1");
    await expect(page.locator('[data-testid="conv-search-next"]')).toBeVisible();
  });

  test("bookmark a turn on an older page, reload: the Bookmarks filter finds it and Load all brings it in", async ({ page }) => {
    test.setTimeout(120_000);
    await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true });
    await mockDaemon(page, turns(300));
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-conversation"]').click();
    await expect(page.locator(ROW).first()).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("100 of 300 turns loaded");

    await page.locator('[data-testid="conv-load-earlier"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("200 of 300 turns loaded", { timeout: 15_000 });
    // The oldest loaded turn is the last row. The list is windowed: its rows get their heights as they come into view.
    const older = page.locator(`${ROW}[data-turn="${turnId(101)}"]`);
    await expect(async () => {
      await page.locator(SCROLL).evaluate((el) => {
        el.scrollTop = el.scrollHeight;
      });
      await expect(older).toBeVisible({ timeout: 500 });
    }).toPass({ timeout: 8_000 });

    const sent: string[] = [];
    // The terminal's own WebSocket-ticket POST is connect/reconnect lifecycle
    // traffic (mintTicket via session.ts connect(); the star handler only
    // writes localStorage), so exactly that method + pathname is exempt from
    // the "no non-GET /api/ request" rule, and from nothing else. A request
    // is still recorded when it:
    //  - is a non-GET /api/ request other than POST /api/terms/<id>/ticket
    //    (e.g. POST /api/terms/t-e2e/other, PUT /api/bookmarks),
    //  - mentions "bookmark" in its URL,
    //  - carries the starred turn id in its URL (e.g. GET ?turn=<id>), or
    //  - carries the starred turn id in its body (a ticket POST included).
    const starred = turnId(101);
    const ticketPath = /^\/api\/terms\/[^/]+\/ticket$/;
    const offending = (method: string, url: string, body: string | null): boolean => {
      const u = new URL(url);
      const lifecycle = method === "POST" && ticketPath.test(u.pathname);
      if (method !== "GET" && u.pathname.startsWith("/api/") && !lifecycle) return true;
      if (url.toLowerCase().includes("bookmark")) return true;
      if (url.includes(starred)) return true;
      return (body ?? "").includes(starred);
    };
    page.on("request", (r) => {
      if (offending(r.method(), r.url(), r.postData())) sent.push(`${r.method()} ${r.url()}`);
    });
    await older.locator('[data-testid="conv-bookmark"]').click();
    await expect(older.locator('[data-testid="conv-bookmark"]')).toHaveAttribute("aria-pressed", "true");
    await page.waitForTimeout(400);
    expect(sent, "starring sends nothing").toEqual([]);
    expect(await page.evaluate((k) => localStorage.getItem(k), KEY)).toBe(JSON.stringify([turnId(101)]));

    await page.reload();
    await page.locator('[data-testid="term-tab-conversation"]').click();
    await expect(page.locator(ROW).first()).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("100 of 300 turns loaded");
    await expect(page.locator('[data-testid="conv-filter-bookmarks"]')).toHaveAttribute("aria-label", "Bookmarks (1)");
    await page.locator('[data-testid="conv-filter-bookmarks"]').click();
    await expect(page.locator('[data-testid="conv-bm-missing"]')).toContainText("1 bookmarked turn not loaded");
    await page.locator('[data-testid="conv-bm-load-all"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("300 of 300 turns loaded", { timeout: 20_000 });
    await expect(page.locator(ROW)).toHaveCount(1);
    await expect(page.locator(`${ROW}[data-turn="${turnId(101)}"] [data-testid="conv-bookmark"]`)).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator('[data-testid="conv-bm-missing"]')).toHaveCount(0);

    // Unstarring the only bookmark empties the Bookmarks view and removes the stored key.
    await page.locator(`${ROW}[data-turn="${turnId(101)}"] [data-testid="conv-bookmark"]`).click();
    await expect(page.getByText("No bookmarked turns")).toBeVisible();
    await expect(page.locator(ROW)).toHaveCount(0);
    expect(await page.evaluate((k) => localStorage.getItem(k), KEY)).toBeNull();
  });
});

test.describe("CONV2 phone 360x640", () => {
  test.use({ viewport: { width: 360, height: 640 }, hasTouch: true, isMobile: true });

  test("sheet at its default detent: the first turn is inside the sheet with 120 px of list; targets are 44 px", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await mockDaemon(page, turns(150));
    await page.addInitScript(() => localStorage.setItem("kb-term-rail-tab", "conversation"));
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-kb-term-layout", "phone", { timeout: 20_000 });
    await page.locator('[data-testid="term-sheet-handle"]').click();
    await expect(page.locator('[data-testid="term-sheet-handle"]')).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator(ROW).first()).toBeVisible({ timeout: 20_000 });

    const vh = 640;
    // The sheet opens with a transition, so its box and the row's come from one instant, at its final place.
    await expect(async () => {
      const parts = { sheet: '[data-testid="term-sheet"]', first: ROW, scroller: SCROLL };
      const { sheet, first, scroller } = await boxesOf(page, parts, { first: true });
      expect(first.y, "first row starts inside the sheet").toBeGreaterThanOrEqual(sheet.y);
      expect(first.y, "first row starts on screen").toBeLessThan(vh);
      const visible = Math.min(scroller.y + scroller.height, vh) - scroller.y;
      expect(visible, "visible list height").toBeGreaterThanOrEqual(120);
    }).toPass(SETTLE);

    // The newest turn is on top; the order control is behind Details, not one more button in the row.
    await expect(page.locator(ROW).first()).toHaveAttribute("data-turn", turnId(150));
    await expect(page.locator('[data-testid="conv-order"]')).toHaveCount(0);
    await page.locator('[data-testid="conv-hint-toggle"]').click();

    for (const t of [
      "conv-filter-all",
      "conv-filter-questions",
      "conv-filter-answers",
      "conv-filter-bookmarks",
      "conv-filter-mine",
      "conv-search-toggle",
      "conv-order",
      "conv-load-earlier",
      "conv-jump-first",
      "conv-jump-latest",
      "conv-hint-toggle",
    ]) {
      const b = await box(page, `[data-testid="${t}"]`);
      expect(b.height, `${t} height`).toBeGreaterThanOrEqual(43.5);
      expect(b.width, `${t} width`).toBeGreaterThanOrEqual(43.5);
    }
    const star = await box(page, '[data-testid="conv-bookmark"]');
    expect(star.height).toBeGreaterThanOrEqual(43.5);
    expect(star.width).toBeGreaterThanOrEqual(43.5);

    await page.getByRole("button", { name: "Newest first" }).click();
    await expect(page.locator(ROW).first()).toHaveAttribute("data-turn", turnId(51));
  });
});
