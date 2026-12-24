import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { openReader, seedReaderMode } from "./fixtures/reader";

// CVPERF - the Conversation view opens on a small newest window and loads older turns when the
// operator scrolls toward the top. A LONG synthetic session (400 turns) is served by a mocked
// `/view` that honours `turns=N` tails, `A..B` ranges and reports `turns_total`; the xterm, the
// real onScroll sequencing and the panel wiring are real. Counts only, no screenshots. CHROMIUM
// desktop only.

const VIEW = "[data-kb-convview]";
const HOST = "[data-kb-term]";
const SCROLL = '[data-testid="convview-scroll"]';
const TURN = '[data-testid="convview-turn"]';
const TOTAL = 400;
/** `OPEN_TURNS` in web/src/hooks/useConvTurns.ts. */
const OPEN_TURNS = 12;

const BOX = [
  "\r\n",
  "─".repeat(100),
  "\r\n> \r\n",
  "─".repeat(100),
  "\r\n  status line\r\n  mode line",
  "\u001b[3A\u001b[3G",
].join("");

const ANSWER = Array.from(
  { length: 6 },
  (_, k) => `Paragraph ${k + 1} of a synthetic answer. ${"filler text for height ".repeat(14)}`,
).join("\n\n");

/** Turn `i`: every second one is a prompt, or, in an agent's long run, only the first. */
function turn(i: number, run = false): unknown {
  const human = run ? i === 0 : i % 2 === 0;
  return {
    id: `t-${String(i).padStart(12, "0")}`,
    ordinal: i,
    role: human ? "human" : "assistant",
    ts: null,
    sidechain: false,
    agent_id: null,
    items: [{ item: "Prose", text: human ? `synthetic operator prompt ${i}` : `synthetic answer ${i}\n\n${ANSWER}` }],
    raw_lines: [i],
  };
}

interface Seen {
  /** Every `/view` request's query string, in order. */
  views: string[];
}

async function mockView(page: Page, run = false): Promise<Seen> {
  const turns = Array.from({ length: TOTAL }, (_, i) => turn(i, run)) as Array<{ ordinal: number }>;
  const gen = `${Math.floor(Date.now() / 1000) - 30}-${TOTAL}`;
  const seen: Seen = { views: [] };
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    const u = new URL(route.request().url());
    seen.views.push(u.search);
    const fields = (u.searchParams.get("fields") ?? "").split(",");
    const spec = u.searchParams.get("turns") ?? "40";
    let picked = turns;
    if (spec === "all") picked = turns;
    else if (/^\d+$/.test(spec)) picked = turns.slice(Math.max(0, turns.length - Number(spec)));
    else if (spec.includes("..")) {
      const [a, b] = spec.split("..").map(Number);
      picked = turns.filter((t) => t.ordinal >= a && t.ordinal <= b);
    }
    const body: Record<string, unknown> = {
      grammar: "session-view/1",
      session_id: SID,
      kb: "mem",
      artifact_id: "synthetic",
      turns_total: turns.length,
      turns_returned: picked.length,
    };
    if (fields.includes("turns")) body.turns = picked;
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
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-convview-perf.html" }),
    }),
  );
  return seen;
}

interface TermSeam {
  __kbTerm: { cols: number; rows: number; buffer: { active: { baseY: number; getLine(y: number): { translateToString(t: boolean): string } | undefined } } };
}

async function lastLine(page: Page): Promise<string> {
  return page.evaluate(() => {
    const t = (document.querySelector("[data-kb-term]") as unknown as TermSeam).__kbTerm;
    const b = t.buffer.active;
    let out = "";
    for (let r = 0; r < t.rows; r += 1) out += `${b.getLine(b.baseY + r)?.translateToString(true) ?? ""}\n`;
    return out;
  });
}

const turnSpecs = (seen: Seen): string[] =>
  seen.views
    .map((q) => new URLSearchParams(q))
    .filter((p) => (p.get("fields") ?? "").split(",").includes("turns"))
    .map((p) => p.get("turns") ?? "");

test.describe("CVPERF desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test("a 400-turn session opens on one small window and loads older turns when scrolled toward the top", async ({ page }) => {
    // In the pane: the row and node budgets below were measured for that box (the full-screen window shows more rows).
    await seedReaderMode(page, "pane");
    await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX });
    const seen = await mockView(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await expect.poll(() => lastLine(page), { timeout: 20_000 }).toContain("mode line");
    await awaitFitSettled(page);
    await openReader(page);

    // The first paint needs only the newest small window.
    await expect.poll(() => page.locator(TURN).count()).toBeGreaterThan(0);
    // Let any follow-up request (link lists, a fill of a short list) settle.
    await page.waitForTimeout(1500);
    const atOpen = turnSpecs(seen);
    expect(atOpen[0]).toBe(String(OPEN_TURNS));
    expect(atOpen.filter((s) => s === "all")).toHaveLength(0);
    // A bounded number of requests at open: the small tail and, at most, one range.
    expect(atOpen.length).toBeLessThanOrEqual(2);
    expect(seen.views.length).toBeLessThanOrEqual(5);
    const first = new URLSearchParams(seen.views.find((q) => new URLSearchParams(q).get("turns") === String(OPEN_TURNS)) ?? "");
    expect(first.get("fields")).toBe("turns,conversation,lean");
    expect(first.get("conv_limit")).toBe("1");

    // A bounded number of rows and nodes at open, not the whole session.
    const turnsAtOpen = await page.locator(TURN).count();
    expect(turnsAtOpen).toBeLessThanOrEqual(3 * OPEN_TURNS);
    const nodes = await page.locator(`${VIEW} *`).count();
    expect(nodes).toBeLessThan(2500);
    await expect(page.locator('[data-testid="convview-caption"]')).toContainText(`of ${TOTAL} turns`);

    // Scrolling toward the top loads the next window and keeps the block being read in view.
    const rangesBefore = turnSpecs(seen).filter((s) => /^\d+\.\.\d+$/.test(s)).length;
    const scroll = page.locator(SCROLL);
    // Park the list a little below the load threshold, with no input on it: nothing may load.
    const parked = await scroll.evaluate((el) => {
      el.scrollTop = Math.round(el.clientHeight * 1.5) + 100;
      return { top: el.scrollTop, room: el.scrollHeight - el.clientHeight, client: el.clientHeight };
    });
    expect(parked.room).toBeGreaterThan(parked.client * 1.5 + 100);
    await page.waitForTimeout(600);
    expect(turnSpecs(seen).filter((s) => /^\d+\.\.\d+$/.test(s)).length).toBe(rangesBefore);
    const reading = await scroll.evaluate((el) => {
      const top = el.getBoundingClientRect().top;
      for (const n of Array.from(el.querySelectorAll<HTMLElement>("[data-block]"))) {
        if (n.getBoundingClientRect().bottom > top) return n.dataset.block ?? "";
      }
      return "";
    });
    expect(reading).not.toBe("");
    // The operator wheels up across the threshold.
    const box = (await scroll.boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.wheel(0, -150);
    await expect.poll(() => page.locator(TURN).count(), { timeout: 10_000 }).toBeGreaterThan(turnsAtOpen);
    expect(turnSpecs(seen).filter((s) => /^\d+\.\.\d+$/.test(s)).length).toBeGreaterThan(rangesBefore);
    // Only the next window came, never the whole session.
    expect(turnSpecs(seen)).not.toContain("all");
    expect(await page.locator(TURN).count()).toBeLessThanOrEqual(turnsAtOpen + 60);

    const place = await page.locator(SCROLL).evaluate((el, key) => {
      const s = el.getBoundingClientRect();
      const n = el.querySelector<HTMLElement>(`[data-block="${key}"]`);
      if (!n) return null;
      const r = n.getBoundingClientRect();
      return { top: r.top - s.top, bottom: r.bottom - s.top, height: s.height };
    }, reading);
    expect(place).not.toBeNull();
    // The block that was at the top is still on screen (the prepend did not throw the reader away).
    expect(place!.bottom).toBeGreaterThan(0);
    expect(place!.top).toBeLessThan(place!.height);
  });

  test("a long run under one prompt mounts only the turns near the screen, and keeps the turn being read when older ones load", async ({ page }) => {
    test.setTimeout(90_000);
    await seedReaderMode(page, "pane");
    await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX });
    await mockView(page, true);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await awaitFitSettled(page);
    await openReader(page);
    await expect.poll(() => page.locator(TURN).count()).toBeGreaterThan(0);

    const scroll = page.locator(SCROLL);
    const loaded = async (): Promise<number> =>
      Number(/the last (\d+) of/.exec((await page.locator('[data-testid="convview-caption"]').textContent()) ?? "")?.[1] ?? 0);
    /** The turn at the list's top edge, or turn `id`: where it stands under that edge. */
    const place = (id: string | null): Promise<{ id: string; offset: number } | null> =>
      scroll.evaluate((el, want) => {
        const top = el.getBoundingClientRect().top;
        for (const t of Array.from(el.querySelectorAll<HTMLElement>("[data-turn]"))) {
          const r = t.getBoundingClientRect();
          if (want === null ? r.bottom > top : t.dataset.turn === want) return { id: t.dataset.turn ?? "", offset: r.top - top };
        }
        return null;
      }, id);

    // 12 turns, then 40 more each time: the list becomes windowed on the way.
    for (let k = 0; k < 3; k += 1) {
      // Let the last press be over: a scroll right after the reader's own input loads by itself.
      await page.waitForTimeout(3000);
      await scroll.evaluate((el) => {
        el.scrollTop = 0;
      });
      await page.waitForTimeout(300);
      const held = await loaded();
      const reading = (await place(null))!;
      await page.locator('[data-testid="convview-load-earlier"]').click();
      await expect.poll(loaded, { timeout: 10_000 }).toBeGreaterThan(held);
      await expect
        .poll(async () => Math.abs(((await place(reading.id))?.offset ?? Number.NaN) - reading.offset), { message: `the place of ${reading.id}` })
        .toBeLessThanOrEqual(2);
    }
    expect(await loaded()).toBeGreaterThan(100);
    expect(await page.locator(TURN).count()).toBeLessThan(80);

    // The end is one press away, and it is the real end.
    await page.locator('[data-testid="convview-latest"]').click();
    await expect.poll(() => scroll.evaluate((el) => el.scrollHeight - el.clientHeight - el.scrollTop)).toBeLessThanOrEqual(2);
    await expect(page.locator(`[data-turn="t-${String(TOTAL - 1).padStart(12, "0")}"]`)).toBeVisible();
    expect(await page.locator(TURN).count()).toBeLessThan(80);
  });
});
