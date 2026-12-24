import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { pressTermMoreRow } from "./fixtures/term-more";
import { BAR_CONVERSATION, termScroll, wheelOverTerm } from "./fixtures/reader";

// CVMIN - the CVVIEW minors, over the real xterm and the fake tap: a cold terminal opens the reader
// from ONE press of its icon while the read is still on its way, a wheel on a cold terminal is only
// the terminal's own scroll-back (no read is started by it), and a stalled agent is not shown as live.
// The `/view` read is mocked with SYNTHETIC turns. CHROMIUM desktop only.

const VIEW = "[data-kb-convview]";
const HOST = "[data-kb-term]";

const BOX = [
  "\r\n",
  "─".repeat(100),
  "\r\n> \r\n",
  "─".repeat(100),
  "\r\n  status line\r\n  mode line",
  "\u001b[3A\u001b[3G",
].join("");

function makeTurns(n: number): unknown[] {
  const out: unknown[] = [];
  for (let i = 0; i < n; i += 1) {
    const human = i % 2 === 0;
    out.push({
      id: `t-${String(i).padStart(12, "0")}`,
      ordinal: i,
      role: human ? "human" : "assistant",
      ts: null,
      sidechain: false,
      agent_id: null,
      items: [{ item: "Prose", text: human ? `synthetic operator prompt ${i}` : `synthetic answer ${i}` }],
      raw_lines: [i],
    });
  }
  return out;
}

/** The mocked read answers after `delayMs`, like a cold read. Returns the list of `/view` requests seen so far. */
async function openTerm(page: Page, delayMs: number): Promise<string[]> {
  const turns = makeTurns(24);
  const gen = `${Math.floor(Date.now() / 1000) - 30}-${turns.length}`;
  const views: string[] = [];
  await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX });
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    views.push(new URL(route.request().url()).search);
    await new Promise((r) => setTimeout(r, delayMs));
    const u = new URL(route.request().url());
    const fields = (u.searchParams.get("fields") ?? "").split(",");
    const body: Record<string, unknown> = {
      grammar: "session-view/1",
      session_id: SID,
      kb: "mem",
      artifact_id: "synthetic",
      turns_total: turns.length,
      turns_returned: turns.length,
    };
    if (fields.includes("turns")) body.turns = turns;
    if (fields.includes("conversation")) {
      body.conversation = {
        schema: "conversation/1",
        total: 0,
        from: null,
        next_cursor: null,
        capture_gen: gen,
        unchanged: u.searchParams.get("conv_gen") === gen,
        rows: [],
      };
    }
    await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-convview.html" }),
    }),
  );
  return views;
}

async function gotoTerm(page: Page): Promise<void> {
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect
    .poll(
      () =>
        page.evaluate(() => {
          const t = (document.querySelector("[data-kb-term]") as unknown as {
            __kbTerm: { rows: number; buffer: { active: { baseY: number; getLine(y: number): { translateToString(t: boolean): string } | undefined } } };
          }).__kbTerm;
          const b = t.buffer.active;
          let out = "";
          for (let r = 0; r < t.rows; r += 1) out += `${b.getLine(b.baseY + r)?.translateToString(true) ?? ""}\n`;
          return out;
        }),
      { timeout: 20_000 },
    )
    .toContain("mode line");
}

test.describe("CVMIN desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test("a cold terminal opens from ONE press of the icon while the read is still on its way, with no second press", async ({ page }) => {
    await openTerm(page, 1500);
    await gotoTerm(page);
    await page.locator(BAR_CONVERSATION).click();
    await expect(page.locator(VIEW)).toBeVisible({ timeout: 10_000 });
    // Nothing more was needed, and the xterm stays pinned at the bottom underneath.
    await expect
      .poll(async () => {
        const s = await termScroll(page);
        return s.y === s.base;
      })
      .toBe(true);
  });

  test("a long wheel up on a cold terminal is the terminal's own scroll-back: it opens nothing, and a key typed after it reaches a closed reader", async ({ page }) => {
    const views = await openTerm(page, 300);
    await gotoTerm(page);
    // The page reads the conversation by itself when the terminal opens: wait until those reads are over
    // (none new for 1.5 s; on a busy machine they land late), so a read counted after this is the wheel's.
    let before = -1;
    await expect
      .poll(
        () => {
          const same = views.length === before;
          before = views.length;
          return same;
        },
        { message: "the page is still reading the conversation", intervals: [1500], timeout: 20_000 },
      )
      .toBe(true);
    await wheelOverTerm(page, -300, 4);
    await expect
      .poll(async () => {
        const s = await termScroll(page);
        return s.y < s.base;
      })
      .toBe(true);
    await page.locator(".xterm-helper-textarea").focus();
    await page.keyboard.press("a");
    // Longer than the read takes: a wheel that still asked for the conversation would have opened it by now.
    await page.waitForTimeout(1800);
    await expect(page.locator(VIEW)).toHaveCount(0);
    expect(views.length, "the wheel starts no conversation read").toBe(before);
  });

  test("a stalled agent is not shown as live: no banner, the stalled wording", async ({ page }) => {
    await openTerm(page, 0);
    await page.route("**/api/sessions/live-status", (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          sessions: [
            {
              session_id: SID,
              harness: "claude",
              holder: "agent",
              state: "stalled",
              source: "hook",
              confidence: "observed",
              since_unix: Math.floor(Date.now() / 1000) - 900,
              since_secs: 900,
              resume: "",
              blocked: false,
              term: TERM_ID,
            },
          ],
        }),
      }),
    );
    await gotoTerm(page);
    await pressTermMoreRow(page, "kb-term-conversation");
    await expect(page.locator(VIEW)).toBeVisible({ timeout: 10_000 });
    const footer = page.locator('[data-testid="convview-footer"]');
    await expect(footer).toHaveAttribute("data-state", "stalled");
    await expect(footer).toContainText("stalled?");
    await expect(page.locator('[data-testid="convview-banner"]')).toHaveCount(0);
  });
});
