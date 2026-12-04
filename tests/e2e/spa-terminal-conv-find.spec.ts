import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { convFindBlock, type FullTurn } from "./conv-find-stub";

// CONV3 - whole-session find in the Conversation tab. The daemon's view and
// session-detail routes are mocked with a stub that mirrors the server's windowing
// and its `conv_q` find over 300 synthetic turns; the full text of turn 20's answer
// carries a word past the 240-char preview the wire row has. CHROMIUM.

const ROW = '[data-testid="conv-row"]';
const WORD = "zebrafish";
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

// The server's full text per turn: the row previews are what the wire carries, this is what find searches.
function fullText(all: Turn[]): FullTurn[] {
  return all.map((t) => ({
    n: t.n,
    id: t.id,
    prompt: t.prompt,
    answer: t.id === turnId(20) ? `${"filler words ".repeat(40)}${WORD} sits past the preview` : t.answer,
  }));
}

async function mockDaemon(page: Page, all: Turn[], seen: URLSearchParams[] = []): Promise<void> {
  const full = fullText(all);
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
    seen.push(url.searchParams);
    const find = convFindBlock(full, url.searchParams.get("conv_q"), url.searchParams.get("conv_q_in"));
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
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-conv-find.html" }),
    }),
  );
}

test.describe("CONV3 find desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("a word only in turn 20's full answer is found on the server without Load all; loading everything turns it client-side", async ({ page }) => {
    test.setTimeout(120_000);
    const seen: URLSearchParams[] = [];
    await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true });
    await mockDaemon(page, turns(300), seen);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-conversation"]').click();
    await expect(page.locator(ROW).first()).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("100 of 300 turns loaded");

    await page.locator('[data-testid="conv-search-toggle"]').click();
    await page.locator('[data-testid="conv-search"]').fill(WORD);
    await expect(page.locator('[data-testid="conv-find-caption"]')).toHaveText(
      "Searched all 300 turns on the server (full prompt and answer text): 1 match",
      { timeout: 10_000 },
    );
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("100 of 300 turns loaded");
    await expect(page.locator('[data-testid="conv-find-hit"]')).toHaveCount(1);
    const hit = page.locator('[data-testid="conv-find-hit"]');
    await expect(hit).toHaveAttribute("data-turn", turnId(20));
    await expect(hit).toContainText(WORD);
    await expect(hit.locator('[data-testid="conv-find-show"]')).toHaveCount(0);
    const open = hit.locator('[data-testid="conv-find-open"]');
    await expect(open).toHaveAttribute("href", new RegExp(`turn=${turnId(20)}`));
    await expect(open).toHaveText("Open turn");
    expect(seen.some((p) => p.get("conv_q") === WORD && p.get("conv_limit") === "1")).toBe(true);

    // Everything loaded: the same query is client-side over the excerpts and the full-text-only hit is gone.
    await page.locator('[data-testid="conv-load-earlier"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("200 of 300 turns loaded", { timeout: 15_000 });
    await page.locator('[data-testid="conv-load-earlier"]').click();
    await expect(page.locator('[data-testid="conv-loaded"]')).toHaveText("300 of 300 turns loaded", { timeout: 15_000 });
    await expect(page.locator('[data-testid="conv-find-caption"]')).toHaveText("Searched all 300 loaded turns (excerpts)");
    await expect(page.locator('[data-testid="conv-search-count"]')).toHaveText("0 matches");
    await expect(page.locator('[data-testid="conv-find-hit"]')).toHaveCount(0);
  });

  test("a held turn gets Show in list; Mine only sends prompt scope", async ({ page }) => {
    test.setTimeout(120_000);
    const seen: URLSearchParams[] = [];
    await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true });
    await mockDaemon(page, turns(300), seen);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-conversation"]').click();
    await expect(page.locator(ROW).first()).toBeVisible({ timeout: 20_000 });

    await page.locator('[data-testid="conv-search-toggle"]').click();
    await page.locator('[data-testid="conv-search"]').fill("synthetic prompt 250");
    const hit = page.locator('[data-testid="conv-find-hit"]');
    await expect(hit).toHaveCount(1, { timeout: 10_000 });
    await hit.locator('[data-testid="conv-find-show"]').click();
    await expect(page.locator(`${ROW}[data-turn="${turnId(250)}"]`)).toBeVisible({ timeout: 8_000 });
    await expect(page.locator(`${ROW}[data-turn="${turnId(250)}"]`)).toHaveAttribute("data-match", "current");

    await page.locator('[data-testid="conv-filter-mine"]').click();
    await expect(page.locator('[data-testid="conv-find-caption"]')).toContainText("prompt text only", { timeout: 10_000 });
    expect(seen.some((p) => p.get("conv_q_in") === "prompt")).toBe(true);
  });
});
