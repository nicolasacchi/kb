import { test, expect, type APIRequestContext, type Page } from "@playwright/test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { touchDrag } from "./fixtures/touch-drag";

// CVVIEW - the Conversation view over the terminal. The daemon's `/view` read is mocked with
// SYNTHETIC turns; the xterm, its real onScroll sequencing, the panel wiring, the geometry and the
// fake tap's recorded input are all real. CHROMIUM desktop only (Firefox measurements are the
// operator's, by hand).

interface Stats {
  inputs: string[];
}

interface State {
  turns: unknown[];
  gen: string;
  missing: boolean;
  turns40Bytes: number | null;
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
    if (fields.includes("turns")) body.turns = picked;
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
  opts: { turns?: number; missing?: boolean; rich?: boolean } = {},
): Promise<{ stats: Stats; st: State }> {
  const turns = opts.rich ? makeRichTurns() : makeTurns(opts.turns ?? 24);
  const st: State = { turns, gen: freshGen(turns.length), missing: opts.missing ?? false, turns40Bytes: null };
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness: "claude",
    tailText: BOX,
  })) as Stats;
  await mockView(page, st);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  // The whole stream, box included, is on screen.
  await expect.poll(() => lastLine(page), { timeout: 20_000 }).toContain("mode line");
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

const geo = (page: Page) =>
  page.evaluate(() => {
    const t = (document.querySelector("[data-kb-term]") as unknown as TermSeam).__kbTerm;
    const r = (sel: string) => {
      const b = document.querySelector(sel)!.getBoundingClientRect();
      return { x: b.x, y: b.y, w: b.width, h: b.height };
    };
    return { cols: t.cols, rows: t.rows, host: r(".kb-term__view"), screen: r(".xterm-screen"), y: t.buffer.active.viewportY, base: t.buffer.active.baseY };
  });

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

/** One notch starts the lazy eligibility read; the long wheel after it opens the view. */
async function openByWheel(page: Page): Promise<void> {
  await wheelOverTerm(page, -30);
  // The mocked read is local; give the eligibility answer time to land before the long wheel.
  await page.waitForTimeout(600);
  await wheelOverTerm(page, -300, 4);
  await expect(page.locator(VIEW)).toBeVisible({ timeout: 10_000 });
}

test.describe("CVVIEW desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test("one notch does not open; a long wheel opens it, pins the xterm and leaves the host box alone", async ({ page }, info) => {
    const { st } = await openTerm(page);
    const before = await geo(page);
    await wheelOverTerm(page, -30);
    await page.waitForTimeout(500);
    await expect(page.locator(VIEW)).toHaveCount(0);

    await openByWheel(page);
    const after = await geo(page);
    // The real onScroll sequencing: the xterm is back at the bottom underneath.
    await expect.poll(async () => (await geo(page)).y).toBe(after.base);
    expect(after.cols).toBe(before.cols);
    expect(after.rows).toBe(before.rows);
    expect(after.host).toEqual(before.host);
    expect(after.screen).toEqual(before.screen);

    // The view's bottom edge is a row boundary of the xterm screen, and the strip holds the prompt box.
    const v = (await page.locator(VIEW).boundingBox())!;
    const cell = after.screen.h / after.rows;
    const edgeRows = (v.y + v.height - after.screen.y) / cell;
    expect(Math.abs(edgeRows - Math.round(edgeRows))).toBeLessThan(0.03);
    expect(after.rows - Math.round(edgeRows)).toBeGreaterThanOrEqual(5);
    info.annotations.push({ type: "turns40-response-bytes", description: String(st.turns40Bytes ?? "not read") });
  });

  test("a wheel over the view scrolls the view, a wheel over the strip is forwarded to it, a wheel over the chrome is re-pinned", async ({ page }) => {
    await openTerm(page, { turns: 40 });
    await openByWheel(page);
    const scroll = page.locator(SCROLL);
    await expect.poll(() => scroll.evaluate((e) => e.scrollHeight > e.clientHeight)).toBe(true);
    const base = (await geo(page)).base;

    const end0 = await scroll.evaluate((e) => e.scrollTop);
    const vb = (await page.locator(VIEW).boundingBox())!;
    await page.mouse.move(vb.x + vb.width / 2, vb.y + vb.height / 2);
    await page.mouse.wheel(0, -200);
    await expect.poll(() => scroll.evaluate((e) => e.scrollTop)).toBeLessThan(end0);
    expect((await geo(page)).y).toBe(base);

    // Over the strip: xterm does not scroll, the view does.
    const g = await geo(page);
    const mid = await scroll.evaluate((e) => e.scrollTop);
    await page.mouse.move(g.screen.x + g.screen.w / 2, g.screen.y + g.screen.h - 20);
    await page.mouse.wheel(0, -200);
    await expect.poll(() => scroll.evaluate((e) => e.scrollTop)).toBeLessThan(mid);
    expect((await geo(page)).y).toBe(base);

    // Over the title bar SCROLLPIN scrolls the terminal; the view's pin brings it back.
    const bar = (await page.locator('[data-testid="kb-term-bar"]').boundingBox())!;
    await page.mouse.move(bar.x + bar.width / 2, bar.y + bar.height / 2);
    await page.mouse.wheel(0, -400);
    await page.waitForTimeout(200);
    await expect.poll(async () => (await geo(page)).y).toBe(base);
  });

  test("typing reaches the tap while it is open; Esc closes it AND reaches the agent; a bare Enter closes it", async ({ page }) => {
    const { stats } = await openTerm(page);
    await openByWheel(page);
    await page.locator(".xterm-helper-textarea").focus();
    await page.keyboard.type("hello");
    await expect.poll(() => typed(stats)).toContain("hello");
    await expect(page.locator(VIEW)).toBeVisible();

    await page.keyboard.press("Escape");
    await expect(page.locator(VIEW)).toHaveCount(0);
    expect(typed(stats)).toContain("\u001b");

    await openByWheel(page);
    await page.locator(".xterm-helper-textarea").focus();
    await page.keyboard.press("Enter");
    await expect(page.locator(VIEW)).toHaveCount(0);
    expect(typed(stats)).toContain("\r");
  });

  test("Back to live closes it and the keyboard goes back to the terminal", async ({ page }) => {
    const { stats } = await openTerm(page);
    await openByWheel(page);
    await page.locator('[data-testid="convview-back"]').click();
    await expect(page.locator(VIEW)).toHaveCount(0);
    await page.keyboard.type("z");
    await expect.poll(() => typed(stats)).toContain("z");
  });

  test("a blocked beat closes it; the Needs you banner is the explanation", async ({ page, request }) => {
    await openTerm(page);
    await beat(request, "start");
    await beat(request, "prompt");
    await openByWheel(page);
    await beat(request, "blocked", { reason: "Claude needs your permission to use Bash", tool: "Bash" });
    await expect(page.locator(VIEW)).toHaveCount(0, { timeout: 25_000 });
    await beat(request, "unblocked");
    await beat(request, "end");
  });

  test("a capture right after a state change appends the new turn to an open view", async ({ page, request }) => {
    const { st } = await openTerm(page);
    await beat(request, "start");
    await openByWheel(page);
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

  test("a missing conversation keeps plain scrolling and says so once", async ({ page }) => {
    await openTerm(page, { missing: true });
    const before = (await geo(page)).y;
    await wheelOverTerm(page, -30);
    await page.waitForTimeout(400);
    await wheelOverTerm(page, -300, 4);
    await page.waitForTimeout(400);
    await expect(page.locator(VIEW)).toHaveCount(0);
    expect((await geo(page)).y).toBeLessThan(before);
    await expect(page.locator('[data-testid="kb-term-status"]')).toContainText("not available yet");
  });

  test("Raw terminal turns auto-open off, the manual entry still works, Raw scrollback closes it", async ({ page }) => {
    await openTerm(page);
    await page.locator('[data-testid="kb-term-more"] > summary').click();
    await page.locator('[data-testid="kb-term-raw"]').check();
    await wheelOverTerm(page, -30);
    await page.waitForTimeout(300);
    await wheelOverTerm(page, -300, 4);
    await page.waitForTimeout(400);
    await expect(page.locator(VIEW)).toHaveCount(0);

    await page.locator('[data-testid="kb-term-conversation"]').click();
    await expect(page.locator(VIEW)).toBeVisible({ timeout: 10_000 });
    await page.locator('[data-testid="convview-raw-scrollback"]').click();
    await expect(page.locator(VIEW)).toHaveCount(0);
  });

  test("the open view, golden", async ({ page }) => {
    await openTerm(page, { rich: true });
    await openByWheel(page);
    await page.evaluate(() => document.fonts.ready);
    // Tools and Shell start folded: open both so the tool lines are in the frame.
    await page.locator('[data-testid="convview-kind-tools"]').click();
    await page.locator('[data-testid="convview-kind-shell"]').click();
    // The rest of the opening gesture is forwarded to the view and scrolls it up: pin the offset
    // so the frame does not depend on how many wheel events landed after the open.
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
    await openByWheel(page);
    await page.locator('[data-testid="convview-kind-tools"]').click();
    await page.locator('[data-testid="convview-kind-shell"]').click();
    const view = page.locator(VIEW);
    // The terminal's own face and size.
    const fonts = await page.evaluate(() => {
      const t = (document.querySelector("[data-kb-term]") as unknown as { __kbTerm: { options: { fontSize: number } } }).__kbTerm;
      const v = getComputedStyle(document.querySelector("[data-kb-convview]")!);
      return { term: t.options.fontSize, view: parseFloat(v.fontSize), family: v.fontFamily };
    });
    expect(fonts.view).toBeCloseTo(fonts.term, 1);
    expect(fonts.family).toContain("JetBrains Mono");
    // The answer is Markdown: heading, list, code panel, table.
    await expect(view.locator("h2.kb-cvmd__h")).toHaveText("Plan");
    await expect(view.locator("ul.kb-cvmd__list li")).toHaveCount(3);
    await expect(view.locator('[data-testid="convmd-codebox"] .kb-cvmd__lang')).toHaveText("ts");
    await expect(view.locator(".kb-cvmd__table th")).toHaveCount(3);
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
      await openByWheel(page);
      const after = await geo(page);
      expect(after.cols).toBe(before.cols);
      expect(after.rows).toBe(before.rows);
      expect(after.host).toEqual(before.host);
      expect(after.screen).toEqual(before.screen);
      const v = (await page.locator(VIEW).boundingBox())!;
      const cell = after.screen.h / after.rows;
      const edgeRows = (v.y + v.height - after.screen.y) / cell;
      expect(Math.abs(edgeRows - Math.round(edgeRows))).toBeLessThan(0.03);
      // The view starts at the pane top and never covers the whole screen.
      expect(v.height).toBeGreaterThan(0);
      expect(v.y + v.height).toBeLessThan(after.screen.y + after.screen.h);
    });
  });
}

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
const WATCH = ".kb-term-phone__watch";

test.describe("CVLOOK phone 390x844", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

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
    const w = (await page.locator(WATCH).boundingBox())!;
    await touchDrag(page, Math.round(w.x + 40), Math.round(w.y + 20), Math.round(w.y + 320));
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

    await expect(page.locator("[data-kb-convview]")).toHaveScreenshot("convview-phone-390x844.png", {
      maxDiffPixelRatio: 0.02,
      mask: [page.locator('[data-testid="convview-footer"]'), page.locator('[data-testid="convview-banner"]')],
    });
  });
});
