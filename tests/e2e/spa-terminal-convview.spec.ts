import { test, expect, type APIRequestContext, type Locator, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { openTermMore, pressTermMoreRow, TERM_MORE_MENU } from "./fixtures/term-more";
import { SETTLE, boxesOf } from "./fixtures/boxes";
import { BAR_CONVERSATION, MORE_CONVERSATION, PANEL, READER_CLOSE, openPhoneReader, openReader, seedReaderMode, type ReaderMode } from "./fixtures/reader";

// CVVIEW - the Conversation view (the reader) over the terminal. The daemon's `/view` read is mocked
// with SYNTHETIC turns; the xterm, its real onScroll sequencing, the panel wiring, the geometry and the
// fake tap's recorded input are all real. CHROMIUM desktop only (Firefox measurements are the
// operator's, by hand).
//
// The reader opens only by the title bar's Conversation icon (fixtures/reader.ts) and never by a
// scroll. This file is about the reader IN THE PANE (today's geometry, the panel's title bar visible),
// so `openTerm` stores that mode; the full-screen window has its own file (spa-terminal-reader.spec.ts).

interface Stats {
  inputs: string[];
}

interface State {
  turns: unknown[];
  gen: string;
  missing: boolean;
  turns40Bytes: number | null;
  /** WAYS-LEFT: the turns the conversation went back from. */
  left?: string[];
}

const VIEW = "[data-kb-convview]";
const HOST = "[data-kb-term]";
const SCROLL = '[data-testid="convview-scroll"]';

const BOX = [
  "\r\n",
  "─".repeat(100),
  "\r\n> \r\n",
  "─".repeat(100),
  "\r\n  status line\r\n  mode line",
  // The agent's box grows upward and the cursor sits on the typed line.
  "\u001b[3A\u001b[3G",
].join("");

function turn(ordinal: number, role: "human" | "assistant", text: string): unknown {
  return {
    id: `t-${String(ordinal).padStart(12, "0")}`,
    ordinal,
    role,
    ts: null,
    sidechain: false,
    agent_id: null,
    items: [{ item: "Prose", text }],
    raw_lines: [ordinal],
  };
}

function makeTurns(n: number): unknown[] {
  const out: unknown[] = [];
  for (let i = 0; i < n; i += 1) {
    out.push(
      i % 2 === 0
        ? turn(i, "human", `synthetic operator prompt number ${i}`)
        : turn(i, "assistant", `synthetic answer ${i}. ${"filler text for height ".repeat(12)}`),
    );
  }
  return out;
}

const FENCE = "```";
const RICH_ANSWER = [
  "## Plan",
  "",
  "I found the cause in `retry.ts`: the **backoff** never resets after a success.",
  "",
  "- reset the counter on success",
  "- cap the delay at *30 s*",
  "- add a regression test",
  "",
  `${FENCE}ts`,
  "export function nextDelay(attempt: number): number {",
  "  return Math.min(30_000, 2 ** attempt * 100); // a long line that scrolls sideways inside its own box",
  "}",
  FENCE,
  "",
  "| file | change | status |",
  "| :--- | :---: | ---: |",
  "| retry.ts | reset on success | done |",
  "| retry.test.ts | new case | todo |",
  "",
  // CVLOOK2: a table with NO alignment row (its columns must read left aligned) and a link whose
  // label is not its host.
  "| step | notes |",
  "| - | - |",
  "| reset | the counter returns to zero |",
  "| cap | never above thirty seconds |",
  "| test | covers the first retry after a success |",
  "",
  "See [the retry docs](https://example.org/path) for the backoff rules.",
].join("\n");

const DIFF = [
  "--- a/src/sync/retry.ts",
  "+++ b/src/sync/retry.ts",
  "@@ -12,7 +12,7 @@ export function nextDelay(attempt: number) {",
  "   const base = 100;",
  "-  return 2 ** attempt * base;",
  "+  return Math.min(30_000, 2 ** attempt * base);",
  " }",
].join("\n");

function tool(name: string, kind: string, headline: string, preview: string, raw: string, isError = false): unknown {
  return {
    item: "ToolCall",
    name,
    kind,
    headline,
    input_view: { kind: "Small", pretty: "{}" },
    result: { preview, is_error: isError, raw },
    unpaired: false,
    path_for_link: null,
  };
}

function richTurn(ordinal: number, role: "human" | "assistant", items: unknown[]): unknown {
  return { ...(turn(ordinal, role, "") as object), items };
}

/** A realistic SYNTHETIC conversation: a prompt, a Markdown answer with every construct, an ok tool, a failed tool with a diff. */
function makeRichTurns(): unknown[] {
  return [
    richTurn(0, "human", [{ item: "Prose", text: "Fix the flaky retry in the sync worker and add a test." }]),
    richTurn(1, "assistant", [
      { item: "Prose", text: RICH_ANSWER },
      tool("Read", "file", "src/sync/retry.ts", "84 lines", "export function nextDelay() {}"),
      tool("Edit", "file", "src/sync/retry.ts", "String to replace not found in file", DIFF, true),
    ]),
    richTurn(2, "human", [{ item: "Prose", text: "Run the tests again." }]),
    richTurn(3, "assistant", [
      tool("Bash", "shell", "npm test -- retry", "12 passed", "PASS src/sync/retry.test.ts\n  12 passed, 0 failed"),
      { item: "Prose", text: "All **12** tests pass now." },
    ]),
  ];
}

function freshGen(total: number): string {
  // Old enough that "now" is not inside the capture, young enough to never be stale.
  return `${Math.floor(Date.now() / 1000) - 30}-${total}`;
}

async function mockView(page: Page, st: State): Promise<void> {
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    if (st.missing) return route.fulfill({ status: 404, body: "" });
    const u = new URL(route.request().url());
    const fields = (u.searchParams.get("fields") ?? "").split(",");
    const spec = u.searchParams.get("turns") ?? "40";
    let picked = st.turns as Array<{ ordinal: number }>;
    if (/^\d+$/.test(spec)) picked = picked.slice(Math.max(0, picked.length - Number(spec)));
    else if (spec.includes("..")) {
      const [a, b] = spec.split("..").map(Number);
      picked = picked.filter((t) => t.ordinal >= a && t.ordinal <= b);
    }
    const body: Record<string, unknown> = {
      grammar: "session-view/1",
      session_id: SID,
      kb: "mem",
      artifact_id: "synthetic",
      turns_total: st.turns.length,
      turns_returned: picked.length,
    };
    if (fields.includes("turns")) {
      body.turns = picked;
      const isIn = (id: string): boolean => (picked as unknown as Array<{ id: string }>).some((t) => t.id === id);
      const within = (st.left ?? []).filter(isIn);
      const elsewhere = (st.left ?? []).filter((id) => !isIn(id));
      if (within.length > 0) body.rewound_turns = within;
      if (elsewhere.length > 0) body.rewound_elsewhere = elsewhere;
    }
    if (fields.includes("conversation")) {
      body.conversation = {
        schema: "conversation/1",
        total: 0,
        from: null,
        next_cursor: null,
        capture_gen: st.gen,
        unchanged: u.searchParams.get("conv_gen") === st.gen,
        rows: [],
      };
    }
    const json = JSON.stringify(body);
    if (fields.includes("turns") && spec === "40") st.turns40Bytes = Buffer.byteLength(json);
    await route.fulfill({ status: 200, contentType: "application/json", body: json });
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-convview.html" }),
    }),
  );
}

async function openTerm(
  page: Page,
  opts: { turns?: number; missing?: boolean; rich?: boolean; shell?: boolean; uuid?: string; mode?: ReaderMode; left?: string[] } = {},
): Promise<{ stats: Stats; st: State }> {
  await seedReaderMode(page, opts.mode ?? "pane");
  const turns = opts.rich ? makeRichTurns() : makeTurns(opts.turns ?? 24);
  if (opts.uuid) turns.push(richTurn(turns.length, "assistant", [{ item: "Prose", text: `Compare with session ${opts.uuid} before you continue.` }]));
  const st: State = { turns, gen: freshGen(turns.length), missing: opts.missing ?? false, turns40Bytes: null, ...(opts.left ? { left: opts.left } : {}) };
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness: "claude",
    tailText: BOX,
  })) as Stats;
  await mockView(page, st);
  await page.goto(`${BASE}/${opts.shell ? "terminals" : "term"}/${TERM_ID}`);
  await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  // The whole stream, box included, is on screen.
  await expect.poll(() => lastLine(page), { timeout: 20_000 }).toContain("mode line");
  // The font may still step (the webfont gate, the debounced resize refit and the fitter's own
  // verification passes): the host says when the last of them has run, so a box read after this
  // line is the box the panel keeps.
  await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-fit", "settled", { timeout: 20_000 });
  // ResizeObserver callbacks run after layout on the next frame, so an initial "settled" can be read
  // before the host's first observer callback marks "pending". Cross two frames (the observer has run
  // by then; no timer) and require "settled" again before any box is read.
  await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
  await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-fit", "settled", { timeout: 20_000 });
  return { stats, st };
}

interface TermSeam {
  __kbTerm: {
    cols: number;
    rows: number;
    buffer: { active: { viewportY: number; baseY: number; getLine(y: number): { translateToString(t: boolean): string } | undefined } };
  };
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

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** The terminal's grid, its host box, its screen box, and where its viewport stands in the buffer. */
interface Geo {
  cols: number;
  rows: number;
  host: Box;
  screen: Box;
  y: number;
  base: number;
}

const geo = (page: Page): Promise<Geo> =>
  page.evaluate(() => {
    const t = (document.querySelector("[data-kb-term]") as unknown as TermSeam).__kbTerm;
    const r = (sel: string) => {
      const b = document.querySelector(sel)!.getBoundingClientRect();
      return { x: b.x, y: b.y, w: b.width, h: b.height };
    };
    return { cols: t.cols, rows: t.rows, host: r(".kb-term__view"), screen: r(".xterm-screen"), y: t.buffer.active.viewportY, base: t.buffer.active.baseY };
  });

/**
 * While the reader is open the terminal's screen keeps its size and stands at the BOTTOM of its host: the
 * room a host taller than its grid has left goes to the reader above, and the prompt is where the eye
 * expects it, at the pane's foot. (Closed, the screen stands at the host's top.)
 */
function expectScreenAtBottom(after: Geo, before: Geo): void {
  expect({ x: after.screen.x, w: after.screen.w, h: after.screen.h }).toEqual({ x: before.screen.x, w: before.screen.w, h: before.screen.h });
  expect(Math.abs(after.screen.y + after.screen.h - (after.host.y + after.host.h)), JSON.stringify({ screen: after.screen, host: after.host })).toBeLessThanOrEqual(1);
}

const typed = (stats: Stats): string =>
  stats.inputs
    .map((f) => JSON.parse(f) as { t: string; data?: string })
    .filter((m) => m.t === "input")
    .map((m) => m.data ?? "")
    .join("");

async function wheelOverTerm(page: Page, deltaY: number, rep = 1): Promise<void> {
  const g = await geo(page);
  await page.mouse.move(g.screen.x + g.screen.w / 2, g.screen.y + 40);
  for (let i = 0; i < rep; i += 1) {
    await page.mouse.wheel(0, deltaY);
    await page.waitForTimeout(40);
  }
}

test.describe("CVVIEW desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test.afterEach(async ({ page }, info) => {
    if (info.status === info.expectedStatus) return;
    const log = await page.evaluate(() => (window as unknown as { __fitLog?: unknown[] }).__fitLog).catch(() => undefined);
    if (log) await info.attach("fit-log.json", { body: JSON.stringify(log, null, 1), contentType: "application/json" });
  });

  test("a wheel of any length scrolls the terminal's own history and opens nothing; the icon opens it, pins the xterm and leaves the host box alone", async ({ page }, info) => {
    // Diagnostic only (FLAKEE2E3): intermittently `.xterm-screen` was bigger after the view opened
    // while cols, rows and the host box were equal, i.e. the font moved. Sample the font, the chip,
    // both boxes and the font-load state on every frame from page load; attached on failure only.
    await page.addInitScript(() => {
      type Sample = { t: number; font: unknown; chip: string; screen: string; host: string; fonts: string; phase: string };
      const log: Sample[] = [];
      (window as unknown as { __fitLog: Sample[] }).__fitLog = log;
      const box = (sel: string): string => {
        const e = document.querySelector<HTMLElement>(sel);
        return e ? `${e.offsetWidth}x${e.offsetHeight}` : "-";
      };
      let last = "";
      const tick = (): void => {
        const h = document.querySelector("[data-kb-term]") as unknown as { __kbTerm?: { options: { fontSize?: number } } } | null;
        const sample = {
          font: h?.__kbTerm?.options.fontSize ?? null,
          chip: document.querySelector('[data-testid="kb-term-font"]')?.textContent ?? "-",
          screen: box(".xterm-screen"),
          host: box(".kb-term__view"),
          fonts: document.fonts.status,
          phase: document.querySelector("[data-kb-term]")?.getAttribute("data-kb-term-phase") ?? "-",
        };
        const key = JSON.stringify(sample);
        if (key !== last && log.length < 2000) {
          last = key;
          log.push({ t: Math.round(performance.now()), ...sample });
        }
        requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    });
    const { st } = await openTerm(page);
    const before = await geo(page);
    // The gesture that used to open it (one notch, a pause, a long wheel) is xterm's own scroll-back now.
    await wheelOverTerm(page, -30);
    await page.waitForTimeout(600);
    await wheelOverTerm(page, -300, 4);
    await expect.poll(async () => (await geo(page)).y).toBeLessThan(before.base);
    await page.waitForTimeout(600);
    await expect(page.locator(VIEW)).toHaveCount(0);

    await openReader(page);
    await expect(page.locator(PANEL)).toHaveAttribute("data-kb-reader", "pane");
    const after = await geo(page);
    // The real onScroll sequencing: the xterm is back at the bottom underneath.
    await expect.poll(async () => (await geo(page)).y).toBe(after.base);
    expect(after.cols).toBe(before.cols);
    expect(after.rows).toBe(before.rows);
    expect(after.host).toEqual(before.host);
    expectScreenAtBottom(after, before);

    // The view's bottom edge is a row boundary of the xterm screen, and the strip holds the prompt box.
    await expect(async () => {
      const { view, screen } = await boxesOf(page, { view: VIEW, screen: ".xterm-screen" }, { first: true });
      const edgeRows = (view.y + view.height - screen.y) / (screen.height / after.rows);
      expect(Math.abs(edgeRows - Math.round(edgeRows))).toBeLessThan(0.03);
      expect(after.rows - Math.round(edgeRows)).toBeGreaterThanOrEqual(5);
    }).toPass(SETTLE);
    info.annotations.push({ type: "turns40-response-bytes", description: String(st.turns40Bytes ?? "not read") });
  });

  test("a wheel over the view scrolls the view, a wheel over the strip is forwarded to it, a wheel over the chrome is re-pinned", async ({ page }) => {
    await openTerm(page, { turns: 40 });
    await openReader(page);
    const scroll = page.locator(SCROLL);
    await expect.poll(() => scroll.evaluate((e) => e.scrollHeight > e.clientHeight)).toBe(true);
    const base = (await geo(page)).base;

    // How far the list stands from its end: older turns load above while it is scrolled toward them, which
    // moves `scrollTop` and not the text, so the distance from the end is what a wheel up makes grow.
    const fromEnd = (): Promise<number> => scroll.evaluate((e) => Math.round(e.scrollHeight - e.clientHeight - e.scrollTop));
    await expect.poll(fromEnd).toBeLessThanOrEqual(2);
    const vb = (await page.locator(VIEW).boundingBox())!;
    await page.mouse.move(vb.x + vb.width / 2, vb.y + vb.height / 2);
    await page.mouse.wheel(0, -200);
    await expect.poll(fromEnd).toBeGreaterThan(100);
    expect((await geo(page)).y).toBe(base);

    // Over the strip: xterm does not scroll, the view does.
    const g = await geo(page);
    await page.waitForTimeout(400);
    const mid = await fromEnd();
    await page.mouse.move(g.screen.x + g.screen.w / 2, g.screen.y + g.screen.h - 20);
    await page.mouse.wheel(0, -200);
    await expect.poll(fromEnd).toBeGreaterThan(mid + 100);
    expect((await geo(page)).y).toBe(base);

    // Over the title bar SCROLLPIN scrolls the terminal; the view's pin brings it back.
    const bar = (await page.locator('[data-testid="kb-term-bar"]').boundingBox())!;
    await page.mouse.move(bar.x + bar.width / 2, bar.y + bar.height / 2);
    await page.mouse.wheel(0, -400);
    await page.waitForTimeout(200);
    await expect.poll(async () => (await geo(page)).y).toBe(base);
  });

  test("typing reaches the tap while it is open; Esc and a bare Enter typed in the terminal reach the agent and do NOT close it", async ({ page }) => {
    const { stats } = await openTerm(page);
    await openReader(page);
    await page.locator(".xterm-helper-textarea").focus();
    await page.keyboard.type("hello");
    await expect.poll(() => typed(stats)).toContain("hello");
    await expect(page.locator(VIEW)).toBeVisible();

    // Esc is the agent's (it interrupts): the reader is not what it closes.
    await page.keyboard.press("Escape");
    await expect.poll(() => typed(stats)).toContain("\u001b");
    await page.keyboard.press("Enter");
    await expect.poll(() => typed(stats)).toContain("\r");
    await page.waitForTimeout(400);
    await expect(page.locator(VIEW)).toBeVisible();
  });

  test("Close closes it and the keyboard goes back to the terminal; the title bar's icon closes it too", async ({ page }) => {
    const { stats } = await openTerm(page);
    await openReader(page);
    await page.locator(READER_CLOSE).click();
    await expect(page.locator(VIEW)).toHaveCount(0);
    await expect(page.locator(PANEL)).not.toHaveAttribute("data-kb-reader", /.+/);
    await page.keyboard.type("z");
    await expect.poll(() => typed(stats)).toContain("z");

    // In the pane the panel's title bar is there: the same icon is the way out as well.
    await openReader(page);
    await expect(page.locator(BAR_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
    await page.locator(BAR_CONVERSATION).click();
    await expect(page.locator(VIEW)).toHaveCount(0);
  });

  test("a permission question does not close it: it stays open, collapsed to its bar or over a strip that shows the question", async ({ page, request }) => {
    await openTerm(page);
    await beat(request, "start");
    await beat(request, "prompt");
    await openReader(page);
    const before = (await page.locator(VIEW).boundingBox())!;
    await beat(request, "blocked", { reason: "Claude needs your permission to use Bash", tool: "Bash" });
    // The page learns of the question on its next live-status read: the title bar says so.
    await expect(page.locator('[data-testid="kb-term-state"]')).toHaveText("needs you", { timeout: 25_000 });
    await page.waitForTimeout(400);
    const view = page.locator(VIEW);
    await expect(view).toHaveCount(1);
    if ((await view.getAttribute("data-collapsed")) !== null) {
      // Collapsed: only its bar, and one sentence that says why.
      await expect(page.locator('[data-testid="convview-collapsed"]')).toBeVisible();
      await expect(page.locator('[data-testid="convview-collapsed"]')).not.toHaveText("");
      await expect(page.locator(READER_CLOSE)).toBeVisible();
    } else {
      // Or the strip grew for the question: the reader gave room, it took none.
      expect((await view.boundingBox())!.height).toBeLessThanOrEqual(before.height + 0.5);
    }
    await beat(request, "unblocked");
    await beat(request, "end");
  });

  test("a capture right after a state change appends the new turn to an open view", async ({ page, request }) => {
    const { st } = await openTerm(page);
    await beat(request, "start");
    await openReader(page);
    await expect(page.locator(VIEW)).toContainText("synthetic answer 23");
    st.turns = makeTurns(26);
    st.gen = freshGen(26);
    await beat(request, "turn_end");
    const seed = await request.post(`${BASE}/api/kb/mem/artifacts`, {
      data: {
        title: `Session transcript 20260701T0900${Date.now() % 10000}Z`,
        body_html: `<pre>${[
          `{"type":"user","timestamp":"2026-07-01T09:00:00Z","cwd":"/work/synthetic","message":{"role":"user","content":"synthetic prompt"}}`,
          `{"type":"assistant","timestamp":"2026-07-01T09:05:00Z","message":{"role":"assistant","content":[{"type":"text","text":"synthetic closing"}]}}`,
        ].join("\n")}</pre>`,
        category: "memory-session",
        session_id: SID,
      },
    });
    expect(seed.ok()).toBeTruthy();
    await expect(page.locator(VIEW)).toContainText("synthetic answer 25", { timeout: 30_000 });
    await beat(request, "end");
  });

  test("a missing conversation: the wheel scrolls the terminal and says nothing; the icon says why nothing opens", async ({ page }) => {
    await openTerm(page, { missing: true });
    const before = (await geo(page)).y;
    await wheelOverTerm(page, -300, 4);
    await page.waitForTimeout(400);
    await expect(page.locator(VIEW)).toHaveCount(0);
    expect((await geo(page)).y).toBeLessThan(before);
    // No scroll hint any more: a wheel is only a wheel.
    await expect(page.locator('[data-testid="kb-term-status"]')).toHaveText("");

    await page.locator(BAR_CONVERSATION).click();
    await expect(page.locator('[data-testid="kb-term-status"]')).toContainText("not available yet");
    await expect(page.locator(VIEW)).toHaveCount(0);
  });

  test("the desktop has no Raw terminal switch and no Raw scrollback: the More row and the icon are one action, Close is the way out", async ({ page }) => {
    await openTerm(page);
    await expect(page.locator('[data-testid="kb-term-bar-raw"]')).toHaveCount(0);
    await openTermMore(page);
    await expect(page.locator(`${TERM_MORE_MENU} [data-testid="kb-term-raw"]`)).toHaveCount(0);
    await expect(page.locator(`${TERM_MORE_MENU} [data-testid="${MORE_CONVERSATION}"]`)).toBeVisible();
    await pressTermMoreRow(page, MORE_CONVERSATION);
    await expect(page.locator(VIEW)).toBeVisible({ timeout: 10_000 });
    await expect(page.locator(BAR_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator('[data-testid="convview-raw-scrollback"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="convview-back"]')).toHaveCount(0);
    await expect(page.locator(VIEW)).not.toContainText("Raw scrollback");
    await expect(page.locator(VIEW)).not.toContainText("Back to live");
    // The row is the icon's action: pressed again it closes.
    await pressTermMoreRow(page, MORE_CONVERSATION);
    await expect(page.locator(VIEW)).toHaveCount(0);
  });

  test("CONVFOLD a tool block opens from its fold line and folds again from its chevron, and the list does not move", async ({ page }) => {
    await openTerm(page, { rich: true });
    await openReader(page);
    await page.waitForTimeout(400);
    // CVRICH1: by default the two folded tool calls of the first answer stand under ONE Worked row and
    // have no fold line of their own. This test is about the per-item fold, so the work fold is turned
    // off through its toolbar toggle first.
    const work = page.locator('[data-testid="convview-work"]');
    await expect(work).toHaveCount(1);
    await expect(work).toContainText("2 steps");
    await expect(work).toContainText("1 failed");
    await expect(page.locator('[data-testid="convview-fold"][data-kb-kind="tools"]')).toHaveCount(0);
    await page.locator('[data-testid="convview-foldwork"]').click();
    await expect(page.locator('[data-testid="convview-foldwork"]')).toHaveAttribute("aria-pressed", "false");
    await expect(work).toHaveCount(0);
    await expect(page.locator('[data-testid="convview-fold"][data-kb-kind="tools"]')).toHaveCount(2);
    const fold = page.locator('[data-testid="convview-fold"][data-kb-kind="tools"]').first();
    await fold.scrollIntoViewIfNeeded();
    const key = (await fold.getAttribute("data-fold-key"))!;
    expect(key).toContain(":tools");
    const text = await fold.textContent();
    // The first block the reader sees, and where it sits in the scroller.
    const firstBlock = (): Promise<{ block: string | null; top: number }> =>
      page.locator(SCROLL).evaluate((sc) => {
        const top = sc.getBoundingClientRect().top;
        for (const n of Array.from(sc.querySelectorAll<HTMLElement>("[data-block]"))) {
          const r = n.getBoundingClientRect();
          if (r.bottom > top) return { block: n.getAttribute("data-block"), top: r.top - top };
        }
        return { block: null, top: 0 };
      });
    // The toggle's own place in the scroller: the browser's scroll anchoring must not fight the list's.
    const toggleY = (loc: Locator): Promise<number> =>
      loc.evaluate((el, scroll) => el.getBoundingClientRect().top - el.closest(scroll)!.getBoundingClientRect().top, SCROLL);
    expect(await page.locator(SCROLL).evaluate((sc) => getComputedStyle(sc).overflowAnchor)).toBe("none");
    const before = await firstBlock();
    const foldY = await toggleY(fold);
    await fold.click();
    const chevron = page.locator(`[data-testid="convview-toolfold"][data-fold-key="${key}"]`);
    await expect(chevron).toBeVisible();
    expect(Math.abs((await toggleY(chevron)) - foldY)).toBeLessThan(2);
    await expect(chevron).toHaveAttribute("aria-expanded", "true");
    const opened = await firstBlock();
    expect(opened.block).toBe(before.block);
    expect(Math.abs(opened.top - before.top)).toBeLessThanOrEqual(2);
    const chevronY = await toggleY(chevron);
    await chevron.click();
    const back = page.locator(`[data-testid="convview-fold"][data-fold-key="${key}"]`);
    await expect(back).toBeVisible();
    expect(Math.abs((await toggleY(back)) - chevronY)).toBeLessThan(2);
    await expect(back).toHaveText(text ?? "");
    const closed = await firstBlock();
    expect(closed.block).toBe(before.block);
    expect(Math.abs(closed.top - before.top)).toBeLessThanOrEqual(2);
  });

  test("CONVLINKS a session id in the text is a link: a click goes to /sessions/:sid and Back returns to the terminal", async ({ page }) => {
    const other = "0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";
    await openTerm(page, { rich: true, uuid: other });
    await openReader(page);
    const link = page.locator(`${VIEW} a[data-kind="session"]`).first();
    await link.scrollIntoViewIfNeeded();
    await expect(link).toHaveText(other);
    await expect(link).toHaveAttribute("href", `/sessions/${other}`);
    await link.click();
    await expect(page).toHaveURL(new RegExp(`/sessions/${other}$`));
    await page.goBack();
    await expect(page).toHaveURL(new RegExp(`/terminals?/${TERM_ID}`));
    await expect(page.locator(HOST)).toBeVisible();
  });

  test("DK-TERM-B the reader's bar: icon chips with count badges, then find, text size, copy, full screen and Close in that order; no sideways scroll with the rail open", async ({ page }) => {
    await openTerm(page, { rich: true, shell: true });
    await expect(page.locator(".kb-termshell__rail")).toBeVisible();
    await openReader(page);
    const ORDER = ["convview-find-input", "convview-font-down", "convview-font-size", "convview-font-up", "convview-copy-all", "convview-full", "convview-close"];
    const m = await page.locator('[data-testid="convview-bar"]').evaluate((bar, ids) => {
      const chips = bar.querySelector(".kb-convview__chips") as HTMLElement;
      const visibleWords = (el: Element): string =>
        Array.from(el.querySelectorAll("span"))
          .filter((s) => s.getBoundingClientRect().width > 2)
          .map((s) => (s.textContent ?? "").trim())
          .filter(Boolean)
          .join("|");
      const box = bar.getBoundingClientRect();
      return {
        barOverflow: bar.scrollWidth - bar.clientWidth,
        chipsOverflow: chips.scrollWidth - chips.clientWidth,
        chipWords: visibleWords(chips),
        chipsRight: chips.getBoundingClientRect().right,
        badges: Array.from(chips.querySelectorAll(".kb-convview__count")).map((c) => getComputedStyle(c, "::after").content),
        controls: ids.map((id) => {
          const el = bar.querySelector(`[data-testid="${id}"]`);
          const r = el?.getBoundingClientRect();
          return { id, left: r?.left ?? null, right: r?.right ?? null, inside: !!r && r.width > 0 && r.left >= box.left - 0.5 && r.right <= box.right + 0.5 };
        }),
      };
    }, ORDER);
    expect(m.barOverflow).toBeLessThanOrEqual(0);
    expect(m.chipsOverflow).toBeLessThanOrEqual(0);
    expect(m.chipWords).toBe("");
    expect(m.badges.length).toBeGreaterThan(0);
    expect(m.badges.every((b) => b !== "none" && b !== "normal" && b !== '""')).toBe(true);
    // At this width nothing folds: every control is drawn inside the bar, after the chips, left to right.
    expect(m.controls.filter((c) => !c.inside).map((c) => c.id), "controls missing from the bar or past its edge").toEqual([]);
    const lefts = m.controls.map((c) => c.left as number);
    expect([...lefts].sort((a, b) => a - b), `bar order ${JSON.stringify(m.controls)}`).toEqual(lefts);
    expect(lefts[0]).toBeGreaterThanOrEqual(m.chipsRight - 0.5);
    await expect(page.locator('[data-testid="convview-raw-scrollback"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="convview-back"]')).toHaveCount(0);
    await expect(page.locator(READER_CLOSE)).toHaveAccessibleName(/close/i);
    await expect(page.locator('[data-testid="convview-kind-claude"]')).toHaveAttribute("aria-label", /^Claude, \d+, (shown|folded)$/);
  });

  test("DK-TERM-B the reader's bar in a 480 px pane: nothing scrolls sideways, the five chips are whole, Close is still in it", async ({ page }) => {
    // The terminal list and the side panel both open: the pane is what is left between them.
    await page.addInitScript(() => window.localStorage.setItem("kb-term-switch-open", "1"));
    await openTerm(page, { rich: true, shell: true });
    // A window this narrow has no room for both: opened by a click here, they stay open in every wider one.
    await page.setViewportSize({ width: 1000, height: 720 });
    const list = page.locator('[data-testid="hub-switch-toggle"]');
    const frame = page.locator('[data-testid="hub-frame"]');
    await page.locator('[data-testid="term-rail-expand"]').click();
    await expect(frame).toHaveAttribute("data-level", "1");
    // Small, medium, large.
    await list.click();
    await list.click();
    await expect(frame).toHaveAttribute("data-level", "6");
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-rail", "open");
    await openReader(page);
    const paneWidth = (): Promise<number> => page.locator(".kb-term__pane").evaluate((e) => e.getBoundingClientRect().width);
    await page.setViewportSize({ width: Math.round(1000 - ((await paneWidth()) - 480)), height: 720 });
    await expect.poll(async () => Math.abs((await paneWidth()) - 480)).toBeLessThanOrEqual(8);
    await page.waitForTimeout(400);
    const m = await page.locator('[data-testid="convview-bar"]').evaluate((bar) => {
      const chips = bar.querySelector(".kb-convview__chips") as HTMLElement;
      const box = bar.getBoundingClientRect();
      const cb = chips.getBoundingClientRect();
      const close = bar.querySelector('[data-testid="convview-close"]')!.getBoundingClientRect();
      return {
        barOverflow: bar.scrollWidth - bar.clientWidth,
        chipsOverflow: chips.scrollWidth - chips.clientWidth,
        chipsCut: Array.from(chips.querySelectorAll<HTMLElement>(".kb-convview__chip--kind"))
          .filter((c) => c.getBoundingClientRect().right > cb.right + 0.5)
          .map((c) => c.dataset.testid),
        chips: chips.querySelectorAll(".kb-convview__chip--kind").length,
        closeInside: close.width > 0 && close.left >= box.left - 0.5 && close.right <= box.right + 0.5,
      };
    });
    const note = JSON.stringify(m);
    expect(m.chips, note).toBe(5);
    expect(m.barOverflow, note).toBeLessThanOrEqual(0);
    expect(m.chipsOverflow, note).toBeLessThanOrEqual(0);
    expect(m.chipsCut, note).toEqual([]);
    expect(m.closeInside, "Close never folds").toBe(true);
  });

  test("the open view, golden", async ({ page }) => {
    await openTerm(page, { rich: true });
    await openReader(page);
    await page.evaluate(() => document.fonts.ready);
    // Tools and Shell start folded: open both so the tool lines are in the frame.
    await page.locator('[data-testid="convview-kind-tools"]').click();
    await page.locator('[data-testid="convview-kind-shell"]').click();
    // The list opens at its end: pin the offset so the frame starts at the first turn.
    await page.waitForTimeout(400);
    await page.locator(SCROLL).evaluate((e) => {
      e.scrollTop = 0;
    });
    await page.waitForTimeout(400);
    const frame = {
      maxDiffPixelRatio: 0.02,
      mask: [page.locator('[data-testid="convview-footer"]'), page.locator('[data-testid="convview-banner"]'), page.locator('[data-testid="kb-term-bar"]')],
    };
    await expect(page.locator('[data-testid="kb-terminal"]')).toHaveScreenshot("convview-open-1280x720.png", frame);
    // The lower half of the same conversation: the table, the tool lines, the failed edit with its diff.
    await page.locator(SCROLL).evaluate((e) => {
      e.scrollTop = e.scrollHeight;
    });
    await page.waitForTimeout(400);
    await expect(page.locator('[data-testid="kb-terminal"]')).toHaveScreenshot("convview-open-1280x720-lower.png", frame);
  });

  test("the look: terminal face and colours, roles, Markdown, tool lines, copy on hover", async ({ page }) => {
    await openTerm(page, { rich: true });
    await openReader(page);
    await page.locator('[data-testid="convview-kind-tools"]').click();
    await page.locator('[data-testid="convview-kind-shell"]').click();
    const view = page.locator(VIEW);
    // The terminal's own face, at the text size chosen for the terminal (14 px by default), not at the
    // font a fit shrank the 120-column grid to: the reader reads the same in the pane and full screen.
    const fonts = await page.evaluate(() => {
      const v = getComputedStyle(document.querySelector("[data-kb-convview]")!);
      return { view: parseFloat(v.fontSize), family: v.fontFamily };
    });
    expect(fonts.view).toBeCloseTo(14, 1);
    expect(fonts.family).toContain("JetBrains Mono");
    // The answer is Markdown: heading, list, code panel, table.
    await expect(view.locator("h2.kb-cvmd__h")).toHaveText("Plan");
    await expect(view.locator("ul.kb-cvmd__list li")).toHaveCount(3);
    await expect(view.locator('[data-testid="convmd-codebox"] .kb-cvmd__lang')).toHaveText("ts");
    await expect(view.locator(".kb-cvmd__table").first().locator("th")).toHaveCount(3);
    await expect(view.locator(".kb-cvmd__table")).toHaveCount(2);
    // Tables: an unaligned column is left aligned, an aligned one keeps its alignment; the header is
    // set off and the even body rows carry the zebra tint.
    const aligns = await view.evaluate((root) => {
      const tables = root.querySelectorAll(".kb-cvmd__table");
      const cell = (t: Element, sel: string) => getComputedStyle(t.querySelector(sel)!).textAlign;
      const rowBg = (t: Element, n: number) => getComputedStyle(t.querySelectorAll("tbody tr")[n]).backgroundColor;
      return {
        alignedMid: getComputedStyle(tables[0].querySelectorAll("th")[1]).textAlign,
        alignedRight: getComputedStyle(tables[0].querySelectorAll("th")[2]).textAlign,
        plainHead: cell(tables[1], "th"),
        plainCell: cell(tables[1], "td"),
        plainCell2: getComputedStyle(tables[1].querySelectorAll("td")[3]).textAlign,
        headRule: getComputedStyle(tables[1].querySelector("th")!).borderBottomWidth,
        odd: rowBg(tables[1], 0),
        even: rowBg(tables[1], 1),
      };
    });
    expect(aligns.alignedMid).toBe("center");
    expect(aligns.alignedRight).toBe("right");
    expect(aligns.plainHead).toBe("left");
    expect(aligns.plainCell).toBe("left");
    expect(aligns.plainCell2).toBe("left");
    expect(aligns.headRule).toBe("2px");
    expect(aligns.even).not.toBe(aligns.odd);
    // A link says where it goes: the title is the real href and the host follows a label that is not it.
    const link = view.locator('a[href="https://example.org/path"]');
    await expect(link).toHaveAttribute("title", "https://example.org/path");
    await expect(link).toHaveText("the retry docs (example.org)");
    // Only a block that really scrolls sideways is a keyboard stop.
    const stops = await view.evaluate((root) =>
      [...root.querySelectorAll<HTMLElement>(".kb-cvmd__pre, .kb-cvmd__tablewrap")].map((e) => ({ over: e.scrollWidth > e.clientWidth, tab: e.getAttribute("tabindex") })),
    );
    expect(stops.length).toBe(3);
    for (const x of stops) expect(x.tab).toBe(x.over ? "0" : null);
    // The role markers share one column: the assistant dot, the tool dot and the operator's ">".
    const cols = await view.evaluate((root) => {
      const ch = (el: Element): number => {
        const m = document.createElement("span");
        m.style.cssText = "position:absolute;visibility:hidden;width:1ch;height:1px";
        el.appendChild(m);
        const w = m.getBoundingClientRect().width;
        m.remove();
        return w;
      };
      const mine = root.querySelector('.kb-convview__item[data-kb-kind="mine"]')!;
      const claude = root.querySelector('.kb-convview__item[data-kb-kind="claude"]')!;
      const before = getComputedStyle(claude, "::before");
      const tool = root.querySelector(".kb-cvtool__dot")!.getBoundingClientRect();
      const toolPx = parseFloat(getComputedStyle(root.querySelector(".kb-cvtool__dot")!).width);
      return {
        mine: mine.getBoundingClientRect().left + ch(mine) / 2,
        claude: claude.getBoundingClientRect().left + parseFloat(before.left) + parseFloat(before.width) / 2,
        tool: tool.left + tool.width / 2,
        claudeDot: parseFloat(before.width),
        toolDot: toolPx,
      };
    });
    expect(Math.abs(cols.claude - cols.tool)).toBeLessThanOrEqual(1);
    expect(Math.abs(cols.mine - cols.tool)).toBeLessThanOrEqual(1);
    expect(Math.abs(cols.claudeDot - cols.toolDot)).toBeLessThanOrEqual(0.5);
    // The view wears the xterm's own theme.
    const theme = await page.evaluate(() => {
      const t = (document.querySelector("[data-kb-term]") as unknown as { __kbTerm: { options: { theme: { background: string } } } }).__kbTerm;
      return { xterm: t.options.theme.background, view: (document.querySelector("[data-kb-convview]") as HTMLElement).style.getPropertyValue("--kbcv-bg") };
    });
    expect(theme.view).toBe(theme.xterm);
    // Code scrolls inside its own box; the list itself never scrolls sideways.
    expect(await view.locator(".kb-cvmd__pre").first().evaluate((e) => getComputedStyle(e).overflowX)).toBe("auto");
    expect(await page.locator(SCROLL).evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
    // Tool lines carry an outcome colour: the ok dot and the failed dot differ.
    const dots = await view.locator(".kb-cvtool__dot").evaluateAll((els) => els.map((e) => getComputedStyle(e).backgroundColor));
    const statuses = await view.locator('[data-testid="convview-toolline"]').evaluateAll((els) => els.map((e) => e.getAttribute("data-status")));
    expect(statuses).toContain("ok");
    expect(statuses).toContain("err");
    expect(dots[statuses.indexOf("ok")]).not.toBe(dots[statuses.indexOf("err")]);
    // The failed edit's diff is coloured.
    await expect(view.locator(".kb-cvdiff__l--add").first()).toBeVisible();
    // No #n ordinals in the flow.
    expect(await view.evaluate((e) => /#\d/.test((e as HTMLElement).innerText))).toBe(false);
    // Latest sits in its own row under the list: scrolled up, it covers no text.
    await page.locator(SCROLL).evaluate((e) => {
      e.scrollTop = 0;
    });
    await expect(page.locator('[data-testid="convview-latest"]')).toBeVisible();
    const gap = await page.evaluate(() => {
      const l = document.querySelector('[data-testid="convview-latest"]')!.getBoundingClientRect();
      const sc = document.querySelector('[data-testid="convview-scroll"]')!.getBoundingClientRect();
      return { latestTop: l.top, scrollBottom: sc.bottom };
    });
    expect(gap.latestTop).toBeGreaterThanOrEqual(gap.scrollBottom - 0.5);
    // Copy shows on hover and is reachable by keyboard.
    const turnEl = view.locator('[data-testid="convview-turn"]').first();
    const head = turnEl.locator(".kb-convview__turnhead");
    await page.mouse.move(2, 2);
    await expect.poll(() => head.evaluate((e) => getComputedStyle(e).opacity)).toBe("0");
    await turnEl.hover();
    await expect.poll(() => head.evaluate((e) => getComputedStyle(e).opacity)).toBe("1");
    await expect(turnEl.locator('[data-testid="convview-copy-prompt"]')).toHaveAttribute("aria-label", "Copy prompt");
  });
});

for (const vp of [
  { tag: "width-bound", width: 1100, height: 1200 },
  { tag: "height-bound", width: 1700, height: 620 },
]) {
  test.describe(`CVVIEW geometry ${vp.tag}`, () => {
    test.use({ viewport: { width: vp.width, height: vp.height }, reducedMotion: "reduce" });

    test("opening changes neither the grid nor the host box, and the edge lies on a row", async ({ page }) => {
      await openTerm(page);
      const before = await geo(page);
      await openReader(page);
      const after = await geo(page);
      expect(after.cols).toBe(before.cols);
      expect(after.rows).toBe(before.rows);
      expect(after.host).toEqual(before.host);
      expectScreenAtBottom(after, before);
      await expect(async () => {
        const { view, screen } = await boxesOf(page, { view: VIEW, screen: ".xterm-screen" }, { first: true });
        const edgeRows = (view.y + view.height - screen.y) / (screen.height / after.rows);
        expect(Math.abs(edgeRows - Math.round(edgeRows))).toBeLessThan(0.03);
        // The view starts at the pane top and never covers the whole screen.
        expect(view.height).toBeGreaterThan(0);
        expect(view.y + view.height).toBeLessThan(screen.y + screen.height);
      }).toPass(SETTLE);
    });
  });
}

// ---- WAYS-LEFT: the line where the conversation went back ----

const tid = (n: number): string => `t-${String(n).padStart(12, "0")}`;
const LEFT = '[data-testid="convview-left"]';
const LEFT_SHOW = '[data-testid="convview-left-show"]';

/** One folded line; Show opens the messages under it and the line itself does not move; Hide folds them again. */
async function expectLeftLine(page: Page): Promise<void> {
  const line = page.locator(LEFT);
  const of = (n: number): Locator => page.locator(`${SCROLL} [data-turn="${tid(n)}"]`);
  await expect(line).toHaveCount(1);
  await expect(line).toContainText("Here the conversation went back. 2 messages were left behind.");
  await expect(of(3)).toHaveCount(1);
  await expect(of(4)).toHaveCount(0);
  await expect(of(5)).toHaveCount(0);
  await expect(of(6)).toHaveCount(1);
  await line.scrollIntoViewIfNeeded();
  await page.waitForTimeout(300);
  const topOf = async (): Promise<number> => (await page.locator(LEFT_SHOW).boundingBox())!.y;
  const before = await topOf();
  await page.locator(LEFT_SHOW).click();
  await expect(of(4)).toHaveCount(1);
  await expect(of(5)).toHaveCount(1);
  await expect(page.locator(LEFT_SHOW)).toHaveText("Hide");
  await page.waitForTimeout(300);
  expect(Math.abs((await topOf()) - before)).toBeLessThanOrEqual(2);
  expect(await page.locator(SCROLL).evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  await page.locator(LEFT_SHOW).click();
  await expect(of(4)).toHaveCount(0);
}

test.describe("WAYS-LEFT desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test("messages that were left behind are one folded line that opens in place", async ({ page }) => {
    await openTerm(page, { turns: 10, left: [tid(4), tid(5)] });
    await openReader(page);
    await expectLeftLine(page);
  });
});

test.describe("WAYS-LEFT phone 390x642", () => {
  test.use({ viewport: { width: 390, height: 642 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

  test("messages that were left behind are one folded line with a 44 px button", async ({ page }) => {
    await installCloseWatcherStub(page);
    await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX, drive: true, viewer: "ws-e2eviewer01" });
    const turns = makeTurns(10);
    await mockView(page, { turns, gen: freshGen(turns.length), missing: false, turns40Bytes: null, left: [tid(4), tid(5)] });
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await openPhoneReader(page);
    const box = (await page.locator(LEFT_SHOW).boundingBox())!;
    expect(box.height).toBeGreaterThanOrEqual(44);
    expect(box.width).toBeGreaterThanOrEqual(44);
    await expectLeftLine(page);
  });
});

async function beat(request: APIRequestContext, event: string, detail?: object): Promise<void> {
  const r = await request.post(`${BASE}/api/sessions/beat`, {
    data: {
      v: 1,
      session_id: SID,
      harness: "claude",
      event,
      at: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
      cwd: "/work/e2e-convview",
      ...(detail ? { detail } : {}),
    },
  });
  expect(r.status(), `beat ${event}`).toBe(200);
}

// ---- the phone golden: the same synthetic conversation at 390x844 over touch ----

const VP = "[data-kb-term-viewport]";
const CONV = ".kb-term-phone__conv";

test.describe("CVLOOK phone 390x844", () => {
  // PHUI-TERM: the phone chrome shrank by about 200 px (direct typing, keyboard closed: the old three header rows, the
  // dock head and the first-run hint row are gone), so the 453 px view these goldens were framed at now needs a
  // 642 px viewport instead of 844. The look is the view's own; the viewport is only how much room it is given.
  test.use({ viewport: { width: 390, height: 642 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

  test("the open view on a phone: no page overflow, 44 px copy targets, code and tables scroll inside, golden", async ({ page }) => {
    await installCloseWatcherStub(page);
    await installFakeTerminal(page, {
      total: 300,
      seedLines: 300,
      harness: "claude",
      tailText: BOX,
      drive: true,
      viewer: "ws-e2eviewer01",
    });
    const turns = makeRichTurns();
    const st: State = { turns, gen: freshGen(turns.length), missing: false, turns40Bytes: null };
    await mockView(page, st);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await expect(page.locator(".kb-drive")).toBeVisible();
    await openPhoneReader(page);
    await expect(page.locator(CONV)).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    await page.locator('[data-testid="convview-kind-tools"]').click();
    await page.locator('[data-testid="convview-kind-shell"]').click();
    const scroll = page.locator(SCROLL);
    // Start the frame at Claude's answer.
    await page.locator('[data-testid="convview-turn"][data-turn="t-000000000001"]').evaluate((e) => e.scrollIntoView({ block: "start" }));
    await page.waitForTimeout(400);

    // No horizontal overflow of the page or of the list; the font is the terminal's.
    expect(await scroll.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
    const px = await page.evaluate(() => ({
      term: Number(document.querySelector("[data-kb-term-viewport]")!.getAttribute("data-kb-term-font")),
      view: parseFloat(getComputedStyle(document.querySelector("[data-kb-convview]")!).fontSize),
    }));
    expect(px.view).toBeCloseTo(px.term, 1);
    // The copy buttons are 44 px targets on a coarse pointer and always visible.
    const copy = page.locator('[data-testid="convview-copy-answer"]').first();
    const box = (await copy.boundingBox())!;
    expect(box.width).toBeGreaterThanOrEqual(43.5);
    expect(box.height).toBeGreaterThanOrEqual(43.5);
    expect(await copy.evaluate((e) => getComputedStyle(e.parentElement!).opacity)).toBe("1");
    // A code block and a table scroll inside their own box.
    const pre = page.locator(".kb-cvmd__pre").first();
    expect(await pre.evaluate((e) => e.scrollWidth > e.clientWidth)).toBe(true);
    expect(await pre.evaluate((e) => getComputedStyle(e).touchAction)).toBe("pan-x pan-y");
    expect(await page.locator(".kb-cvmd__tablewrap").first().evaluate((e) => getComputedStyle(e).overflowX)).toBe("auto");

    // No button of a code block lies on its code, and an answer with three actions keeps its full
    // width under them: they are a row above it, not a float beside it.
    const code = await page.evaluate(() => {
      const on = (a: DOMRect, b: DOMRect): boolean => a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5;
      const boxes = [...document.querySelectorAll('[data-testid="convmd-codebox"]')];
      const covered = boxes.flatMap((box) => {
        const pre = box.querySelector(".kb-cvmd__pre");
        if (!pre) return [];
        return [...box.querySelectorAll(".kb-cvmd__codehead button")].filter((b) => on(b.getBoundingClientRect(), pre.getBoundingClientRect()));
      }).length;
      const narrowed = [...document.querySelectorAll(".kb-convview__turn--acts")].filter((turn) => {
        const md = turn.querySelector(".kb-cvmd");
        return md !== null && md.getBoundingClientRect().width < turn.getBoundingClientRect().width - (md.getBoundingClientRect().left - turn.getBoundingClientRect().left) - 1;
      }).length;
      return { boxes: boxes.length, acts: document.querySelectorAll(".kb-convview__turn--acts").length, covered, narrowed };
    });
    expect(code.boxes).toBeGreaterThan(0);
    expect(code.acts).toBeGreaterThan(0);
    expect(code.covered).toBe(0);
    expect(code.narrowed).toBe(0);

    // PHUICONV: one 44 px icon row: Close, five 48 px kind chips (no sideways scroll), Find and
    // "Text size and copy"; every control sits in the same band and the row fits the phone.
    const bar = await page.evaluate(() => {
      const r = (sel: string) => document.querySelector(sel)!.getBoundingClientRect();
      const bar = r('[data-testid="convview-bar"]');
      const parts = ['[data-testid="convview-kind-claude"]', '[data-testid="convview-find-open"]', '[data-testid="convview-options"]', '[data-testid="convview-close"]'].map((s) => {
        const b = r(s);
        return { sel: s, mid: b.top + b.height / 2, w: b.width, h: b.height, right: b.right };
      });
      const chips = document.querySelector(".kb-convview__chips") as HTMLElement;
      return { height: bar.height, mid: bar.top + bar.height / 2, parts, chipsScroll: chips.scrollWidth > chips.clientWidth, chipsOverflowX: getComputedStyle(chips).overflowX };
    });
    expect(bar.height).toBeLessThanOrEqual(44.5);
    for (const p of bar.parts) expect(Math.abs(p.mid - bar.mid), p.sel).toBeLessThanOrEqual(4);
    expect(bar.chipsScroll).toBe(false);
    const find = bar.parts[1];
    expect(find.w).toBeGreaterThanOrEqual(43.5);
    expect(find.h).toBeGreaterThanOrEqual(43.5);
    for (const p of bar.parts) expect(p.right, p.sel).toBeLessThanOrEqual(390);
    // The tail row, the return hint, the banner button, Back to live and Raw scrollback are gone from the phone view;
    // there is no full-screen button here (the phone's title bar stays).
    await expect(page.locator('[data-testid="convview-tail"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="convview-hint"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="convview-banner-raw"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="convview-back"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="convview-raw-scrollback"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="convview-full"]')).toHaveCount(0);
    await expect(page.locator(READER_CLOSE)).toBeVisible();
    await expect(page.locator('[data-testid="convview-options"]')).toHaveAttribute("aria-label", "Text size and copy");
    // Both blocks that scroll sideways are keyboard stops here.
    expect(await page.locator(".kb-cvmd__pre").first().getAttribute("tabindex")).toBe("0");
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);

    await expect(page.locator("[data-kb-convview]")).toHaveScreenshot("convview-phone-390x844.png", {
      maxDiffPixelRatio: 0.02,
      mask: [page.locator('[data-testid="convview-footer"]'), page.locator('[data-testid="convview-banner"]')],
    });

    // The same view scrolled to the tool lines and the diff, with Latest showing.
    await page.locator('[data-testid="convview-toolunit"]').first().evaluate((e) => e.scrollIntoView({ block: "start" }));
    await page.waitForTimeout(400);
    await expect(page.locator('[data-testid="convview-latest"]')).toBeVisible();
    await expect(page.locator("[data-kb-convview]")).toHaveScreenshot("convview-phone-390x844-tools.png", {
      maxDiffPixelRatio: 0.02,
      mask: [page.locator('[data-testid="convview-footer"]'), page.locator('[data-testid="convview-banner"]')],
    });
  });
});

// CONVREADER - a file or commit chip opens the kb-code reader only through the operator-declared
// `[kb.*] code_repos` map of the session's corpus; without it the chip stays a copy button.
test.describe("CONVREADER the declared repo map", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  const FULL_SHA = "abcdef1234567890abcdef1234567890abcdef12";

  async function mockRefs(page: Page, codeRepos: Record<string, string> | null): Promise<void> {
    // The real kbs list plus the session's corpus row ("mem", as the mocked /view names it).
    await page.route(/\/api\/kbs(\?.*)?$/, async (route) => {
      const real = await route.fetch();
      const list = ((await real.json()) as Record<string, unknown>[]).filter((k) => k.name !== "mem");
      list.push({
        name: "mem",
        path: "/srv/mem",
        doc_count: 1,
        last_index_at: null,
        memory_scope: null,
        default_search_category: null,
        code_url: "https://code.example",
        embedding_model: null,
        ...(codeRepos ? { code_repos: codeRepos } : {}),
      });
      await route.fulfill({ response: real, json: list });
    });
    await page.route(new RegExp(`/api/sessions/${SID}/card(\\?.*)?$`), (route) =>
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ schema: "kb-session-card/1", session_id: SID, kb: "mem", summary: { project_slug: "proj" } }) }),
    );
    await page.route(`**/api/sessions/${SID}/files`, (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ files: [{ path: "/work/example/src/a.rs", basename: "a.rs", action: "edit", in_corpus: false, via_subagent: false }] }),
      }),
    );
    await page.route(`**/api/sessions/${SID}/commits`, (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ commits: [{ kind: "commit", sha: FULL_SHA.slice(0, 7), sha_full: FULL_SHA, repo_root: "/work/example", resolved: true, trailers: [], subject: "synthetic" }] }),
      }),
    );
    await page.context().route("https://code.example/**", (route) => route.fulfill({ status: 200, contentType: "text/html", body: "<title>reader</title>" }));
  }

  async function openWithChips(page: Page): Promise<void> {
    const { st } = await openTerm(page, { rich: true });
    st.turns.push(richTurn(st.turns.length, "assistant", [{ item: "Prose", text: `Edited src/a.rs:42 in ${FULL_SHA.slice(0, 7)} today.` }]));
    await openReader(page);
  }

  test("a file chip opens the reader at the line and a commit chip its commit page, in a new tab with no opener", async ({ page }) => {
    await mockRefs(page, { "/work/example": "example" });
    await openWithChips(page);
    const file = page.locator(`${VIEW} a[data-kind="file"]`).last();
    await file.scrollIntoViewIfNeeded();
    await expect(file).toHaveAttribute("href", "https://code.example/r/example/src/a.rs?line=42");
    await expect(file).toHaveAttribute("rel", "noopener noreferrer");
    const [popup] = await Promise.all([page.waitForEvent("popup"), file.click()]);
    await popup.waitForURL("https://code.example/r/example/src/a.rs?line=42");
    expect(await popup.evaluate(() => window.opener)).toBeNull();
    await popup.close();
    const commit = page.locator(`${VIEW} a[data-kind="commit"]`).last();
    await expect(commit).toHaveAttribute("href", `https://code.example/r/example/~commit/${FULL_SHA}`);
    const [popup2] = await Promise.all([page.waitForEvent("popup"), commit.click()]);
    await popup2.waitForURL(`https://code.example/r/example/~commit/${FULL_SHA}`);
    await popup2.close();
  });

  test("without the declared map the chips are copy buttons that say why", async ({ page }) => {
    await mockRefs(page, null);
    await openWithChips(page);
    const file = page.locator(`${VIEW} button[data-kind="file"]`).last();
    await file.scrollIntoViewIfNeeded();
    await expect(file).toHaveAttribute("title", /code_repos/);
    await expect(page.locator(`${VIEW} a[data-kind="file"]`)).toHaveCount(0);
    await expect(page.locator(`${VIEW} a[data-kind="commit"]`)).toHaveCount(0);
  });
});
