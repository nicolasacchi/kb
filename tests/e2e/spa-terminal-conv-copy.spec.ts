import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// CONVCOPY - "Copy answer" in the Conversation tab. The daemon's view route is mocked: the
// conversation projection (sparse ordinals, anchors at 3, 6, 9, ...) and the turns window
// (`fields=turns&turns=A..B`). Nothing is fetched before the click; a click asks for the row's
// end (`conv_from=<n>&conv_limit=2`) and then its span; the clipboard gets the FULL final answer
// (5 KB, not the 280-char excerpt). CHROMIUM (clipboard-read).

const ROW = '[data-testid="conv-row"]';
const COUNT = 5;
const FULL = `FULLANSWER ${"synthetic sentence about the change. ".repeat(140)}END`;
const NOT_CAPTURED = "Full answer not captured yet. Copy excerpt copies what the rail shows.";
const turnId = (i: number): string => `t-${i.toString(16).padStart(12, "0")}`;

interface Mock {
  urls: string[];
  /** When set, the turns route answers 404. */
  gone: { on: boolean };
}

function rowsOf() {
  return Array.from({ length: COUNT }, (_, k) => {
    const i = k + 1;
    return {
      n: 3 * i,
      id: turnId(i),
      ts: null,
      prompt: `synthetic prompt ${i}`,
      answer: FULL.slice(0, 280),
      asks: [],
      commits: [],
      files_touched: 0,
      errors: 0,
      subagents: { n: 0, errors: 0 },
    };
  });
}

function turnsFor(from: number, to: number) {
  const out = [];
  for (let i = 1; i <= COUNT; i += 1) {
    const base = 3 * i;
    const mk = (ordinal: number, role: string, items: unknown[], id: string) => ({
      id,
      ordinal,
      role,
      ts: null,
      sidechain: false,
      agent_id: null,
      items,
      raw_lines: [],
    });
    const all = [
      mk(base, "human", [{ item: "Prose", text: `synthetic prompt ${i}` }], turnId(i)),
      mk(base + 1, "assistant", [{ item: "Prose", text: "working on it" }], `t-a${i}1`.padEnd(14, "0")),
      mk(base + 2, "assistant", [{ item: "Prose", text: FULL }], `t-a${i}2`.padEnd(14, "0")),
    ];
    for (const t of all) if (t.ordinal >= from && t.ordinal <= to) out.push(t);
  }
  return out;
}

async function mockDaemon(page: Page): Promise<Mock> {
  const rows = rowsOf();
  const gen = `${Math.floor(Date.now() / 1000)}-${rows.length}`;
  const mock: Mock = { urls: [], gone: { on: false } };
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    const url = new URL(route.request().url());
    const fields = url.searchParams.get("fields");
    if (fields === "turns") {
      mock.urls.push(`turns=${url.searchParams.get("turns")}`);
      if (mock.gone.on) return route.fulfill({ status: 404, body: "" });
      const m = /^(\d+)\.\.(\d+)$/.exec(url.searchParams.get("turns") ?? "");
      const turns = m ? turnsFor(Number(m[1]), Number(m[2])) : [];
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          grammar: "session-view/1",
          session_id: SID,
          kb: "mem",
          artifact_id: "synthetic",
          turns_total: COUNT * 3,
          turns_returned: turns.length,
          turns,
        }),
      });
    }
    if (fields !== "conversation") return route.fallback();
    const fromRaw = url.searchParams.get("conv_from");
    if (fromRaw !== null) mock.urls.push(`conv_from=${fromRaw}&conv_limit=${url.searchParams.get("conv_limit")}`);
    const from = fromRaw === null ? null : Number(fromRaw);
    const limit = Number(url.searchParams.get("conv_limit") ?? "100");
    const start = from === null ? Math.max(0, rows.length - limit) : rows.findIndex((r) => r.n >= from);
    const win = rows.slice(start, start + limit);
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        grammar: "session-view/1",
        session_id: SID,
        kb: "mem",
        artifact_id: "synthetic",
        turns_total: COUNT * 3,
        conversation: {
          schema: "conversation/1",
          total: rows.length,
          from: win[0]?.n ?? null,
          next_cursor: null,
          capture_gen: gen,
          unchanged: false,
          rows: win,
        },
      }),
    });
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-conv-copy.html" }),
    }),
  );
  return mock;
}

const clip = (page: Page): Promise<string> => page.evaluate(() => navigator.clipboard.readText());

async function scenario(page: Page, phone: boolean): Promise<void> {
  const mock = await mockDaemon(page);
  if (phone) {
    await page.addInitScript(() => localStorage.setItem("kb-term-rail-tab", "conversation"));
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-kb-term-layout", "phone", { timeout: 20_000 });
    await page.locator('[data-testid="term-sheet-handle"]').click();
    await expect(page.locator('[data-testid="term-sheet-handle"]')).toHaveAttribute("aria-expanded", "true");
  } else {
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-conversation"]').click();
  }
  await expect(page.locator(ROW)).toHaveCount(COUNT, { timeout: 20_000 });
  // Nothing fetches the turns before a click, and no per-row conv_from request either.
  expect(mock.urls.filter((u) => u.startsWith("turns="))).toEqual([]);
  expect(mock.urls).toEqual([]);

  // PHUICONV: on the phone, Copy answer sits behind the row's More button.
  const answerBtn = async (row: Locator): Promise<Locator> => {
    if (phone) {
      const more = row.locator('[data-testid="conv-more"]');
      if ((await more.getAttribute("aria-expanded")) !== "true") await more.click();
    }
    return row.locator('[data-testid="conv-copy-answer"]');
  };
  // A middle row: its end comes from the next anchor (ordinal 9 -> span 6..8). The newest turn is the first row.
  const mid = page.locator(ROW).nth(COUNT - 2);
  if (phone) {
    await answerBtn(mid);
    // Thumb-reachable: every tool button sits inside its card and the viewport, >= 44 px tall.
    const card = await mid.locator(".kb-convrail__card").boundingBox();
    const vp = page.viewportSize();
    for (const id of ["conv-copy", "conv-copy-answer"]) {
      const b = await mid.locator(`[data-testid="${id}"]`).boundingBox();
      expect(b && card && vp).toBeTruthy();
      expect(b!.height).toBeGreaterThanOrEqual(44);
      expect(b!.x).toBeGreaterThanOrEqual(card!.x - 1);
      expect(b!.x + b!.width).toBeLessThanOrEqual(card!.x + card!.width + 1);
      expect(b!.x + b!.width).toBeLessThanOrEqual(vp!.width);
    }
  }
  await (await answerBtn(mid)).click();
  await expect.poll(() => clip(page)).toBe(FULL);
  expect(mock.urls).toEqual(["conv_from=6&conv_limit=2", "turns=6..8"]);

  // The excerpt button still copies the preview.
  await mid.locator('[data-testid="conv-copy"]').click();
  await expect.poll(() => clip(page)).toBe(`synthetic prompt 2\n\n${FULL.slice(0, 280)}`);

  // The newest turn asks an open-ended range.
  mock.urls.length = 0;
  await (await answerBtn(page.locator(ROW).first())).click();
  await expect.poll(() => mock.urls.length).toBe(2);
  expect(mock.urls[0]).toBe("conv_from=15&conv_limit=2");
  expect(mock.urls[1]).toBe("turns=15..4294967295");
  await expect.poll(() => clip(page)).toBe(FULL);

  // No capture: the caption shows and the clipboard keeps the excerpt copied above.
  await page.locator(ROW).first().locator('[data-testid="conv-copy"]').click();
  const before = await clip(page);
  mock.gone.on = true;
  await (await answerBtn(mid)).click();
  await expect(mid.locator('[data-testid="conv-copy-answer-note"]')).toHaveText(NOT_CAPTURED);
  expect(await clip(page)).toBe(before);
}

test.describe("CONVCOPY desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("Copy answer fetches the full answer on click, sparse ordinals, last row open-ended, 404 caption", async ({ page, context }) => {
    test.setTimeout(120_000);
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true });
    await scenario(page, false);
  });
});

test.describe("CONVCOPY phone 390x844", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("the phone sheet copies the full answer too", async ({ page, context }) => {
    test.setTimeout(120_000);
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await scenario(page, true);
  });
});
