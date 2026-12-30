import { test, expect, type APIRequestContext, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { convFindBlock } from "./conv-find-stub";

// CONVPAGE - page through a whole session in the Conversation tab. The daemon's
// view and session-detail routes are mocked with a stub that mirrors the
// server's windowing (tail window without conv_from, forward window with it)
// over 300 synthetic turns whose ordinals are sparse (n = 3 * i). The
// session.captured event that drives the newest-window refetch is the real one,
// from seeding a synthetic capture. CHROMIUM desktop only.

const SCROLL = '[data-testid="conv-scroll"]';
const ROW = '[data-testid="conv-row"]';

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

const turnId = (i: number): string => `t-${i.toString(16).padStart(12, "0")}`;

function turns(count: number): Turn[] {
  return Array.from({ length: count }, (_, k) => {
    const i = k + 1;
    return {
      n: 3 * i,
      id: turnId(i),
      ts: null,
      prompt: i === 20 ? `synthetic prompt ${i} zebrafish` : `synthetic prompt ${i}`,
      answer: `synthetic answer ${i}`,
      asks: [],
      commits: [],
      files_touched: 0,
      errors: 0,
      subagents: { n: 0, errors: 0 },
    };
  });
}

interface Server {
  all: Turn[];
  gen: string;
  calls: URLSearchParams[];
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

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

async function mockDaemon(page: Page, server: Server): Promise<void> {
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    const url = new URL(route.request().url());
    if (url.searchParams.get("fields") !== "conversation") return route.fallback();
    server.calls.push(url.searchParams);
    const fromRaw = url.searchParams.get("conv_from");
    const from = fromRaw === null ? null : Number(fromRaw);
    const limit = Number(url.searchParams.get("conv_limit") ?? "100");
    const find = convFindBlock(server.all, url.searchParams.get("conv_q"), url.searchParams.get("conv_q_in"));
    const unchanged = find === undefined && from === null && url.searchParams.get("conv_gen") === server.gen;
    const w = windowOf(server.all, server.gen, from, limit);
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        grammar: "session-view/1",
        session_id: SID,
        kb: "mem",
        artifact_id: "synthetic",
        turns_total: server.all.length,
        conversation: { schema: "conversation/1", ...w, unchanged, rows: unchanged ? [] : w.rows, ...(find ? { find } : {}) },
      }),
    });
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-conv-page.html" }),
    }),
  );
}

async function openConversation(page: Page, server: Server): Promise<void> {
  await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true });
  await admit(page);
  await mockDaemon(page, server);
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await page.locator('[data-testid="term-tab-conversation"]').click();
  await expect(page.locator(ROW)).not.toHaveCount(0, { timeout: 20_000 });
}

// The first row whose bottom edge is below the scroller's top, with its top
// offset RELATIVE to the scroller (immune to the outer panel scrolling).
async function firstVisible(page: Page): Promise<{ id: string; offset: number } | null> {
  return page.evaluate((sel) => {
    const sc = document.querySelector(sel);
    if (!sc) return null;
    const top = sc.getBoundingClientRect().top;
    for (const el of Array.from(sc.querySelectorAll<HTMLElement>('[data-testid="conv-row"]'))) {
      const r = el.getBoundingClientRect();
      if (r.bottom > top + 1) return { id: el.dataset.turn ?? "", offset: r.top - top };
    }
    return null;
  }, SCROLL);
}

async function offsetOf(page: Page, id: string): Promise<number | null> {
  return page.evaluate(
    ([sel, want]) => {
      const sc = document.querySelector(sel);
      if (!sc) return null;
      const top = sc.getBoundingClientRect().top;
      const el = Array.from(sc.querySelectorAll<HTMLElement>('[data-testid="conv-row"]')).find((e) => e.dataset.turn === want);
      return el ? el.getBoundingClientRect().top - top : null;
    },
    [SCROLL, id] as const,
  );
}

async function inView(page: Page, id: string): Promise<boolean> {
  return page.evaluate(
    ([sel, want]) => {
      const sc = document.querySelector(sel);
      if (!sc) return false;
      const s = sc.getBoundingClientRect();
      const el = Array.from(sc.querySelectorAll<HTMLElement>('[data-testid="conv-row"]')).find((e) => e.dataset.turn === want);
      if (!el) return false;
      const r = el.getBoundingClientRect();
      return r.bottom > s.top && r.top < s.bottom;
    },
    [SCROLL, id] as const,
  );
}

async function expectStable(page: Page, id: string, offset: number): Promise<void> {
  const gap = async (): Promise<number> => {
    const o = await offsetOf(page, id);
    return o === null ? 99_999 : Math.abs(o - offset);
  };
  await expect.poll(gap, { timeout: 5_000 }).toBeLessThanOrEqual(2);
  await page.waitForTimeout(400);
  expect(await gap()).toBeLessThanOrEqual(2);
}

async function scrollTo(page: Page, top: number): Promise<void> {
  await page.locator(SCROLL).evaluate((el, t) => {
    el.scrollTop = t;
  }, top);
  await page.waitForTimeout(150);
}

/** The button that loads older turns, at the end of the list, in view and at rest: a windowed list measures on its way. */
async function toLoadEarlier(page: Page): Promise<void> {
  const end = (): Promise<number> =>
    page.locator(SCROLL).evaluate((el) => {
      el.scrollTop = el.scrollHeight;
      return el.scrollHeight;
    });
  await expect(async () => {
    const was = await end();
    await page.waitForTimeout(200);
    expect(await end()).toBe(was);
  }).toPass({ timeout: 8_000 });
  await expect(page.locator('[data-testid="conv-load-earlier"]')).toBeInViewport();
}

async function seedCapture(request: APIRequestContext, tag: string): Promise<void> {
  const seed = await request.post(`${BASE}/api/kb/mem/artifacts`, {
    data: {
      title: `Session transcript 20260701T0900${tag}${Date.now() % 10000}Z`,
      body_html: `<pre>${[
        `{"type":"user","timestamp":"2026-07-01T09:00:00Z","cwd":"/work/synthetic","message":{"role":"user","content":"synthetic prompt"}}`,
        `{"type":"assistant","timestamp":"2026-07-01T09:05:00Z","message":{"role":"assistant","content":[{"type":"text","text":"synthetic closing"}]}}`,
      ].join("\n")}</pre>`,
      category: "memory-session",
      session_id: SID,
    },
  });
  expect(seed.ok()).toBeTruthy();
}

test.describe("CONVPAGE Conversation paging desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("the newest turn is on top; Load earlier twice, at the end, keeps the viewed row put; jump to both ends", async ({ page }) => {
    test.setTimeout(120_000);
    const server: Server = { all: turns(300), gen: `${Math.floor(Date.now() / 1000)}-300`, calls: [] };
    await openConversation(page, server);

    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("100 of 300 turns loaded");
    await expect(page.locator(ROW)).toHaveCount(100);
    await expect(page.locator(ROW).first()).toHaveAttribute("data-turn", turnId(300));
    expect(await inView(page, turnId(300))).toBe(true);

    for (const loaded of [200, 300]) {
      await toLoadEarlier(page);
      const before = await firstVisible(page);
      expect(before).not.toBeNull();
      await page.locator('[data-testid="conv-load-earlier"]').click();
      await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText(`${loaded} of 300 turns loaded`, { timeout: 15_000 });
      await expectStable(page, before!.id, before!.offset);
    }
    await expect(page.locator('[data-testid="conv-load-earlier"]')).toHaveCount(0);
    // 300 rows are windowed: far fewer than 300 are in the DOM.
    expect(await page.locator(ROW).count()).toBeLessThan(60);

    await page.locator('[data-testid="conv-jump-first"]').click();
    await expect.poll(() => inView(page, turnId(1)), { timeout: 8_000 }).toBe(true);
    await page.locator('[data-testid="conv-jump-latest"]').click();
    await expect.poll(() => inView(page, turnId(300)), { timeout: 8_000 }).toBe(true);

    // Every older page was a forward window with the server's own contract.
    expect(server.calls.some((c) => c.get("conv_from") !== null)).toBe(true);
  });

  test("a phrase on the oldest page: the server finds it, loading the turns turns the search client-side", async ({ page }) => {
    test.setTimeout(120_000);
    const server: Server = { all: turns(300), gen: `${Math.floor(Date.now() / 1000)}-300`, calls: [] };
    await openConversation(page, server);

    await page.locator('[data-testid="conv-search-toggle"]').click();
    await page.locator('[data-testid="conv-search"]').fill("zebrafish");
    // Turns 1-200 are not loaded: the whole session is searched on the server and the caption says so.
    await expect(page.locator('[data-testid="conv-find-caption"]')).toContainText("Searched all 300 turns on the server", { timeout: 10_000 });
    await expect(page.locator('[data-testid="conv-find-caption"]')).toContainText("1 match");
    await expect(page.locator('[data-testid="conv-search-count"]')).toHaveText("1 of 1");
    await expect(page.locator('[data-testid="conv-find-hit"]')).toHaveCount(1);
    await expect(page.locator('[data-testid="conv-find-show"]')).toHaveCount(0);
    expect(server.calls.some((c) => c.get("conv_q") === "zebrafish")).toBe(true);

    await page.locator('[data-testid="conv-load-earlier"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("200 of 300 turns loaded", { timeout: 15_000 });
    await page.locator('[data-testid="conv-load-earlier"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("300 of 300 turns loaded", { timeout: 15_000 });
    // Every turn held: the find is client-side again and says so.
    await expect(page.locator('[data-testid="conv-find-caption"]')).toHaveText("Searched all 300 loaded turns (excerpts)");
    await expect(page.locator('[data-testid="conv-search-count"]')).toHaveText("1 of 1");
    await page.locator('[data-testid="conv-search-next"]').click();
    await expect.poll(() => inView(page, turnId(20)), { timeout: 8_000 }).toBe(true);
    await expect(page.locator(`${ROW}[data-turn="${turnId(20)}"]`)).toHaveAttribute("data-match", "current");
  });

  test("a new turn: a reader further down does not see the list move, one at the top sees the turn", async ({ page, request }) => {
    test.setTimeout(120_000);
    const server: Server = { all: turns(120), gen: `${Math.floor(Date.now() / 1000)}-120`, calls: [] };
    await openConversation(page, server);

    await scrollTo(page, 2000);
    const read = await firstVisible(page);
    expect(read).not.toBeNull();
    server.all = turns(121);
    server.gen = `${Math.floor(Date.now() / 1000) + 1}-121`;
    await seedCapture(request, "c");
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("101 of 121 turns loaded", { timeout: 30_000 });
    await expectStable(page, read!.id, read!.offset);

    await page.locator('[data-testid="conv-jump-latest"]').click();
    await expect.poll(() => inView(page, turnId(121)), { timeout: 8_000 }).toBe(true);
    server.all = turns(122);
    server.gen = `${Math.floor(Date.now() / 1000) + 2}-122`;
    await seedCapture(request, "d");
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("102 of 122 turns loaded", { timeout: 30_000 });
    await expect.poll(() => inView(page, turnId(122)), { timeout: 8_000 }).toBe(true);
  });

  test("oldest first is one press, survives a reload, and loads older turns at the top without a jump", async ({ page }) => {
    test.setTimeout(120_000);
    const server: Server = { all: turns(300), gen: `${Math.floor(Date.now() / 1000)}-300`, calls: [] };
    await openConversation(page, server);
    await page.getByRole("button", { name: "Newest first" }).click();
    await expect(page.locator(ROW).first()).toHaveAttribute("data-turn", turnId(201));
    await page.reload();
    await page.locator('[data-testid="term-tab-conversation"]').click();
    await expect(page.locator(ROW).first()).toHaveAttribute("data-turn", turnId(201), { timeout: 20_000 });

    const before = await firstVisible(page);
    expect(before!.id).toBe(turnId(201));
    await page.locator('[data-testid="conv-load-earlier"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("200 of 300 turns loaded", { timeout: 15_000 });
    await expectStable(page, before!.id, before!.offset);
    await page.locator('[data-testid="conv-jump-latest"]').click();
    await expect.poll(() => inView(page, turnId(300)), { timeout: 8_000 }).toBe(true);
    await page.locator('[data-testid="conv-jump-first"]').click();
    await expect.poll(() => inView(page, turnId(1)), { timeout: 8_000 }).toBe(true);
  });

  test("a new capture keeps the older rows; a shrunk session drops them with a caption", async ({ page, request }) => {
    test.setTimeout(120_000);
    const server: Server = { all: turns(300), gen: `${Math.floor(Date.now() / 1000)}-300`, calls: [] };
    await openConversation(page, server);

    await page.locator('[data-testid="conv-load-earlier"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("200 of 300 turns loaded", { timeout: 15_000 });

    // One more turn lands under a new generation: the older rows are kept.
    server.all = turns(301);
    server.gen = `${Math.floor(Date.now() / 1000) + 1}-301`;
    await seedCapture(request, "a");
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("201 of 301 turns loaded", { timeout: 30_000 });
    await expect(page.locator('[data-testid="conv-reset"]')).toHaveCount(0);

    // The session shrinks: the older rows are dropped, never mixed, and it says so.
    server.all = turns(250);
    server.gen = `${Math.floor(Date.now() / 1000) + 2}-250`;
    await seedCapture(request, "b");
    await expect(page.locator('[data-testid="conv-reset"]')).toBeVisible({ timeout: 30_000 });
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("100 of 250 turns loaded");
  });
});
