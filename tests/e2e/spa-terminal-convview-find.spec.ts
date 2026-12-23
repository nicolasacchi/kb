import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { openReader, seedReaderMode } from "./fixtures/reader";

// CVFIND - find in the Conversation view. The daemon's `/view` read is mocked with SYNTHETIC turns
// (120 turns, a tail window of 40) and answers `conv_q` like the server's find: matches over prompt
// text only. The xterm, the panel wiring, the list and the find slot are real. CHROMIUM desktop only.
// The reader is opened by its icon and is full screen here (its default).

interface Stats {
  inputs: string[];
}

interface Mock {
  reqs: string[];
}

const VIEW = "[data-kb-convview]";
const HOST = "[data-kb-term]";
const SCROLL = '[data-testid="convview-scroll"]';
const INPUT = '[data-testid="convview-find-input"]';
const TOTAL = 120;
const PROMPT_NEEDLE = "quokka";
const RAW_NEEDLE = "zebra-only-in-raw";
const RAW_TURN = 50;

const BOX = ["\r\n", "─".repeat(100), "\r\n> \r\n", "─".repeat(100), "\r\n  status line\r\n  mode line", "\u001b[3A\u001b[3G"].join("");

const idOf = (n: number): string => `t-${String(n).padStart(12, "0")}`;

function turn(n: number): Record<string, unknown> {
  const human = n % 2 === 0 || n === 3;
  let items: unknown[] = [{ item: "Prose", text: human ? `synthetic operator prompt number ${n}` : `synthetic answer ${n}. ${"filler text for height ".repeat(12)}` }];
  if (n === 3) items = [{ item: "Prose", text: `an early prompt about the ${PROMPT_NEEDLE} question` }];
  if (n === RAW_TURN) {
    const call = (headline: string, raw: string) => ({
      item: "ToolCall",
      name: "Bash",
      kind: "other",
      headline,
      input_view: { kind: "Small", pretty: "" },
      result: { preview: "done", is_error: false, raw },
      unpaired: false,
      path_for_link: null,
    });
    items = [call("first tool call", `output line with ${RAW_NEEDLE} inside`), call("second tool call", "nothing to see")];
  }
  return { id: idOf(n), ordinal: n, role: human ? "human" : "assistant", ts: null, sidechain: false, agent_id: null, items, raw_lines: [n] };
}

async function mockView(page: Page): Promise<Mock> {
  const turns = Array.from({ length: TOTAL }, (_, i) => turn(i));
  const gen = `${Math.floor(Date.now() / 1000) - 30}-${TOTAL}`;
  const mock: Mock = { reqs: [] };
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    const u = new URL(route.request().url());
    mock.reqs.push(u.search);
    const fields = (u.searchParams.get("fields") ?? "").split(",");
    const spec = u.searchParams.get("turns") ?? "40";
    let picked = turns as Array<{ ordinal: number }>;
    if (spec === "all") picked = turns as Array<{ ordinal: number }>;
    else if (/^\d+$/.test(spec)) picked = picked.slice(Math.max(0, picked.length - Number(spec)));
    else if (spec.includes("..")) {
      const [a, b] = spec.split("..").map(Number);
      picked = picked.filter((t) => t.ordinal >= a && t.ordinal <= b);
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
      const q = u.searchParams.get("conv_q");
      const conversation: Record<string, unknown> = {
        schema: "conversation/1",
        total: 0,
        from: null,
        next_cursor: null,
        capture_gen: gen,
        unchanged: u.searchParams.get("conv_gen") === gen,
        rows: [],
      };
      if (q !== null) {
        const needle = q.toLowerCase();
        const matches = (turns as Array<{ id: string; ordinal: number; role: string; items: Array<{ item: string; text?: string }> }>)
          .filter((t) => t.role === "human" && t.items.some((i) => i.item === "Prose" && (i.text ?? "").toLowerCase().includes(needle)))
          .map((t) => ({ n: t.ordinal, id: t.id, field: "prompt", excerpt: (t.items[0].text ?? "").slice(0, 80) }));
        conversation.find = { q, scope: "all", total_matches: matches.length, truncated: false, matches };
      }
      body.conversation = conversation;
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
  return mock;
}

async function open(page: Page): Promise<{ stats: Stats; mock: Mock }> {
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX })) as Stats;
  const mock = await mockView(page);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await awaitFitSettled(page);
  await openReader(page);
  return { stats, mock };
}

const typed = (stats: Stats): string =>
  stats.inputs
    .map((f) => JSON.parse(f) as { t: string; data?: string })
    .filter((m) => m.t === "input")
    .map((m) => m.data ?? "")
    .join("");

const turnsSpec = (reqs: string[]): string[] =>
  reqs.map((r) => new URLSearchParams(r).get("turns") ?? "").filter((s) => s !== "");

async function typeQuery(page: Page, q: string): Promise<void> {
  await page.locator(INPUT).click();
  await page.keyboard.type(q);
}

test.describe("CVFIND desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test("a hit in an old window loads the gap, scrolls to the turn and marks the word", async ({ page }) => {
    const { mock } = await open(page);
    await expect(page.locator(`[data-turn="${idOf(3)}"]`)).toHaveCount(0);
    await typeQuery(page, PROMPT_NEEDLE);
    const hit = page.locator('[data-testid="convview-find-g1-hit"]');
    await expect(hit).toHaveCount(1, { timeout: 10_000 });
    // Group 1 never asks for every turn; group 2 does not exist yet.
    expect(turnsSpec(mock.reqs)).not.toContain("all");
    await expect(page.locator('[data-testid="convview-find-g2-head"]')).toHaveCount(0);

    await hit.click();
    await expect.poll(() => turnsSpec(mock.reqs).some((s) => /^0\.\.\d+$/.test(s))).toBe(true);
    const target = page.locator(`[data-turn="${idOf(3)}"]`);
    await expect(target).toBeVisible({ timeout: 10_000 });
    const mark = page.locator('mark[data-active="true"]');
    await expect(mark).toHaveText(PROMPT_NEEDLE);
    await expect
      .poll(async () => {
        const s = (await page.locator(SCROLL).boundingBox())!;
        const m = (await mark.boundingBox())!;
        return m.y >= s.y - 1 && m.y + m.height <= s.y + s.height + 1;
      })
      .toBe(true);
  });

  test("group 2 only after the button; a hit inside a folded tool result expands that line only", async ({ page }) => {
    const { mock } = await open(page);
    await typeQuery(page, RAW_NEEDLE);
    await expect(page.locator('[data-testid="convview-find-g1"]')).toContainText("No matches", { timeout: 10_000 });
    await expect(page.locator('[data-testid="convview-find-g2-hit"]')).toHaveCount(0);
    expect(turnsSpec(mock.reqs)).not.toContain("all");

    await page.locator('[data-testid="convview-find-tools"]').click();
    const g2 = page.locator('[data-testid="convview-find-g2-hit"]');
    await expect(g2).toHaveCount(1, { timeout: 10_000 });
    expect(turnsSpec(mock.reqs).filter((s) => s === "all")).toHaveLength(1);
    await expect(page.locator('[data-testid="convview-find-g2-head"]')).toContainText(`(${TOTAL} of ${TOTAL} turns loaded)`);

    await g2.click();
    const raw = page.locator('[data-testid="convview-raw"]');
    await expect(raw).toHaveCount(1, { timeout: 10_000 });
    await expect(raw.locator('mark[data-active="true"]')).toHaveText(RAW_NEEDLE);
    // The sibling tool call in the same turn is still a fold line.
    await expect(page.locator('[data-testid="convview-fold"]', { hasText: "second tool call" })).toBeVisible();
  });

  test("Esc clears the find first and the keyboard stays in the reader, on its list; a typed character still goes to the prompt", async ({ page }) => {
    const { stats } = await open(page);
    await typeQuery(page, PROMPT_NEEDLE);
    await expect(page.locator('[data-testid="convview-find-g1-hit"]')).toHaveCount(1, { timeout: 10_000 });
    await page.keyboard.press("Escape");
    await expect(page.locator(INPUT)).toHaveValue("");
    await expect(page.locator(VIEW)).toBeVisible();
    await expect(page.locator('[data-testid="convview-find-panel"]')).toHaveCount(0);
    await expect(page.locator(SCROLL)).toBeFocused();
    await page.keyboard.type("hello");
    await expect.poll(() => typed(stats)).toContain("hello");
  });

  test("Esc on an empty find hands the keyboard to the reader's list; the next Esc closes the reader and the agent does not get it", async ({ page }) => {
    const { stats } = await open(page);
    await page.locator(INPUT).click();
    await page.keyboard.press("Escape");
    await expect(page.locator(SCROLL)).toBeFocused();
    await expect(page.locator(VIEW)).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.locator(VIEW)).toHaveCount(0);
    expect(typed(stats), "both were the reader's keys").not.toContain("\u001b");
    // Closed, the keyboard is the terminal's again.
    await page.keyboard.type("z");
    await expect.poll(() => typed(stats)).toContain("z");
  });

  // R9: while the reader is open the panel's Find is the READER's find; the terminal's own is for the closed state.
  test("the panel's Find icon opens and focuses the reader's own find, not the terminal's", async ({ page }) => {
    // In the pane, where the panel's title bar (and its Find icon) is there beside the open reader.
    await seedReaderMode(page, "pane");
    await open(page);
    await page.locator('[data-testid="kb-term-find-toggle"]').click();
    await expect(page.locator(INPUT)).toBeFocused();
    await expect(page.locator('[data-testid="kb-term-find-input"]')).toHaveCount(0);
    await expect(page.locator(VIEW)).toBeVisible();
  });
});
