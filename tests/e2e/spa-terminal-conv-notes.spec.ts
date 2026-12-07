import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { convFindBlock } from "./conv-find-stub";

// CONV3 - browser-local turn notes in the Conversation tab. The daemon's view and
// session-detail routes are mocked with a stub that mirrors the server's windowing
// (and the whole-session find) over 300 synthetic turns. A note is browser-local:
// saving makes no request and only `kb-term-conv-notes:<sid>` is written; no
// request, URL or body ever carries the note text. CHROMIUM.

const ROW = '[data-testid="conv-row"]';
const KEY = `kb-term-conv-notes:${SID}`;
const NOTE = "revisit the retry budget here";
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
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-conv-notes.html" }),
    }),
  );
}

async function box(page: Page, sel: string) {
  const b = await page.locator(sel).first().boundingBox();
  expect(b, `${sel} has a box`).not.toBeNull();
  return b as { x: number; y: number; width: number; height: number };
}

test.describe("CONV3 notes desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("a note on turn 5 survives a reload, is filtered and searched, and never leaves the browser", async ({ page }) => {
    test.setTimeout(120_000);
    await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true });
    await mockDaemon(page, turns(300));
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-conversation"]').click();
    await expect(page.locator(ROW).first()).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("100 of 300 turns loaded");
    // Turn 5 is on an older page: load everything so it can be reached in the list.
    await page.locator('[data-testid="conv-load-earlier"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("200 of 300 turns loaded", { timeout: 15_000 });
    await page.locator('[data-testid="conv-load-earlier"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("300 of 300 turns loaded", { timeout: 15_000 });
    await page.locator('[data-testid="conv-jump-first"]').click();
    const row5 = page.locator(`${ROW}[data-turn="${turnId(5)}"]`);
    await expect(row5).toBeVisible({ timeout: 8_000 });

    const requests: string[] = [];
    page.on("request", (r) => {
      requests.push(`${r.method()} ${r.url()} ${r.postData() ?? ""}`);
    });
    await row5.locator('[data-testid="conv-note-toggle"]').click();
    await row5.locator('[data-testid="conv-note-input"]').fill(NOTE);
    await row5.locator('[data-testid="conv-note-save"]').click();
    await expect(row5.locator('[data-testid="conv-note-text"]')).toHaveText(NOTE);
    await page.waitForTimeout(400);
    expect(requests.filter((r) => r.includes(NOTE) || r.includes(encodeURIComponent(NOTE)) || r.includes(NOTE.replace(/ /g, "+"))), "saving a note sends nothing").toEqual([]);
    expect(await page.evaluate((k) => localStorage.getItem(k), KEY)).toBe(JSON.stringify({ [turnId(5)]: NOTE }));
    const keys = await page.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith("kb-term-conv-notes")));
    expect(keys.sort()).toEqual(["kb-term-conv-notes-index", KEY].sort());

    await page.reload();
    await page.locator('[data-testid="term-tab-conversation"]').click();
    await expect(page.locator(ROW).first()).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("100 of 300 turns loaded");
    await expect(page.locator('[data-testid="conv-filter-bookmarks"]')).toHaveAttribute("aria-label", "Bookmarks (1)");
    await page.locator('[data-testid="conv-filter-bookmarks"]').click();
    await expect(page.locator('[data-testid="conv-bm-missing"]')).toContainText("1 bookmarked or noted turn not loaded");
    await page.locator('[data-testid="conv-bm-load-all"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("300 of 300 turns loaded", { timeout: 20_000 });
    await expect(page.locator(ROW)).toHaveCount(1);
    await expect(page.locator(`${ROW}[data-turn="${turnId(5)}"] [data-testid="conv-note-text"]`)).toHaveText(NOTE);

    // The note text is searchable (every turn is held: the client-side lane).
    await page.locator('[data-testid="conv-filter-all"]').click();
    await page.locator('[data-testid="conv-search-toggle"]').click();
    await page.locator('[data-testid="conv-search"]').fill("retry budget");
    await expect(page.locator('[data-testid="conv-find-caption"]')).toHaveText("Searched all 300 loaded turns (excerpts)");
    await expect(page.locator('[data-testid="conv-search-count"]')).toHaveText("1 of 1");

    // Delete removes the note, the pill count and the stored key.
    await page.locator('[data-testid="conv-search-toggle"]').click();
    const again = page.locator(`${ROW}[data-turn="${turnId(5)}"]`);
    await page.locator('[data-testid="conv-jump-first"]').click();
    await expect(again).toBeVisible({ timeout: 8_000 });
    await again.locator('[data-testid="conv-note-toggle"]').click();
    await again.locator('[data-testid="conv-note-delete"]').click();
    await expect(again.locator('[data-testid="conv-note-text"]')).toHaveCount(0);
    expect(await page.evaluate((k) => localStorage.getItem(k), KEY)).toBeNull();
    await expect(page.locator('[data-testid="conv-filter-bookmarks"]')).toHaveAttribute("aria-label", "Bookmarks (0)");
  });
});

test.describe("CONV3 notes phone 360x640", () => {
  test.use({ viewport: { width: 360, height: 640 }, hasTouch: true, isMobile: true });

  test("the note editor and its buttons are 44 px targets", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await mockDaemon(page, turns(150));
    await page.addInitScript(() => localStorage.setItem("kb-term-rail-tab", "conversation"));
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-kb-term-layout", "phone", { timeout: 20_000 });
    await page.locator('[data-testid="term-sheet-handle"]').click();
    await expect(page.locator('[data-testid="term-sheet-handle"]')).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator(ROW).first()).toBeVisible({ timeout: 20_000 });

    // PHUICONV: the note control sits behind the row's More button on the phone.
    await page.locator('[data-testid="conv-more"]').first().click();
    const toggle = await box(page, '[data-testid="conv-note-toggle"]');
    expect(toggle.height).toBeGreaterThanOrEqual(43.5);
    expect(toggle.width).toBeGreaterThanOrEqual(43.5);
    await page.locator('[data-testid="conv-note-toggle"]').first().click();
    await expect(page.locator('[data-testid="conv-note-editor"]')).toBeVisible();
    for (const t of ["conv-note-input", "conv-note-save", "conv-note-cancel"]) {
      const b = await box(page, `[data-testid="${t}"]`);
      expect(b.height, `${t} height`).toBeGreaterThanOrEqual(43.5);
    }
    for (const t of ["conv-note-save", "conv-note-cancel"]) {
      const b = await box(page, `[data-testid="${t}"]`);
      expect(b.width, `${t} width`).toBeGreaterThanOrEqual(43.5);
    }
  });
});
