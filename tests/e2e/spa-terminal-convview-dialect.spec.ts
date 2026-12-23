import { join } from "node:path";
import { test, expect, type Page, type TestInfo } from "./fixtures/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX } from "./fixtures/conv-view-mock";
import { awaitFitSettled } from "./fixtures/term-fit";
import { SETTLE, boxesOfAll } from "./fixtures/boxes";
import { pressTermMoreRow } from "./fixtures/term-more";

// CVRICH1 - the Conversation view's dialect, in the real browser over the real xterm and the fake
// tap: the work fold and the Thinking kind, the `:::` directive blocks and the quote callout, the
// drawn `svg` and `mermaid` fences, and TeX math from the lazy chunk. The `/view` read is mocked
// with INVENTED turns (one prompt, two turns of work, one Markdown answer). CHROMIUM desktop only.

const VIEW = "[data-kb-convview]";
const HOST = "[data-kb-term]";
const SCROLL = '[data-testid="convview-scroll"]';
const WORK = '[data-testid="convview-work"]';
const FOLD = '[data-testid="convview-fold"]';
const FOLD_WORK_KEY = "kb-term-convview-foldwork";

const idOf = (n: number): string => `t-${String(n).padStart(12, "0")}`;

const THINKING = "The warm-up job and the reader start together, so the reader can win the race.";
const INTRO = "The reader starts before the warm-up has finished.";
const DETAILS_TITLE = "Why the cache missed";
const DETAILS_BODY = "The warm-up ran after the first read had already gone to the store.";
const TAB_A = "The reader asked the store on every start.";
const TAB_B = "The reader waits for the ready mark, then asks the cache.";
const NOTE_BODY = "Keys are derived from the shard name.";
const WARNING_BODY = "The ready mark must be cleared on every deploy.";
const SHELL_LINE = "Run echo $HOME to see where the cache directory lives.";
/** What the svg fence would leave behind if it ever reached the page as markup. */
const SVG_ID = "cvrich-fence-svg";
const SVG_FLAG = "__cvrichFenceRan";

const FENCE = "```";
const MERMAID = ["flowchart TD", "  deploy[Deploy] --> warm[Warm the cache]", "  warm --> ready[Mark ready]", "  ready --> read[Serve reads]"];
const SVG = [
  `<svg id="${SVG_ID}" viewBox="0 0 240 80" width="240" height="80">`,
  `  <script>window.${SVG_FLAG} = true;</script>`,
  '  <rect x="4" y="4" width="232" height="72" rx="8" fill="none" stroke="currentColor"/>',
  '  <circle cx="40" cy="40" r="18" fill="var(--accent)"/>',
  '  <text x="72" y="46" fill="currentColor" font-size="16">ready gate</text>',
  "</svg>",
];

const ANSWER = [
  `${INTRO} The pieces below walk through the fix.`,
  "",
  `:::details ${DETAILS_TITLE}`,
  DETAILS_BODY,
  ":::",
  "",
  `${FENCE}mermaid`,
  ...MERMAID,
  FENCE,
  "",
  `${FENCE}svg`,
  ...SVG,
  FENCE,
  "",
  ":::tabs",
  ":::tab Before",
  TAB_A,
  ":::",
  ":::tab After",
  TAB_B,
  ":::",
  ":::",
  "",
  ":::note Cache keys",
  NOTE_BODY,
  ":::",
  "",
  "> [!WARNING]",
  `> ${WARNING_BODY}`,
  "",
  ":::columns",
  ":::column Reads",
  "Reads go to the cache once it is ready.",
  ":::",
  ":::column Writes",
  "Writes always go to the store.",
  ":::",
  ":::",
  "",
  ":::steps Rollout",
  "- \u2713 add the ready mark",
  "- \u2717 clear it on deploy",
  "- \u25cb switch the readers",
  ":::",
  "",
  ":::stats",
  "- 42 \u00b7 checks passed",
  "- 3 \u00b7 retries",
  "- 12 ms \u2192 9 ms \u00b7 median read",
  ":::",
  "",
  "The miss window grows as $x^2$ when the shard count doubles.",
  "",
  "$$",
  "\\int_0^1 x^2 \\, dx = \\frac{1}{3}",
  "$$",
  "",
  SHELL_LINE,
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

function turn(ordinal: number, role: "human" | "assistant", items: unknown[]): unknown {
  return { id: idOf(ordinal), ordinal, role, ts: null, sidechain: false, agent_id: null, items, raw_lines: [ordinal] };
}

/** One prompt; a thought and two tool calls; a failed edit and a shell command; the Markdown answer. */
function makeTurns(): unknown[] {
  return [
    turn(0, "human", [{ item: "Prose", text: "Why does the first read after a deploy miss the cache, and what would fix it?" }]),
    turn(1, "assistant", [
      { item: "Thinking", empty: false, len: THINKING.length, text: THINKING },
      tool("Read", "file", "src/cache/warm.ts", "61 lines", "export function warm() {}"),
      tool("Grep", "other", "markReady", "2 matches", "src/cache/warm.ts:14\nsrc/cache/reader.ts:9"),
    ]),
    turn(2, "assistant", [
      tool("Edit", "file", "src/cache/reader.ts", "String to replace not found in file", "String to replace not found in file", true),
      tool("Bash", "shell", "npm test -- warm", "9 passed", "PASS src/cache/warm.test.ts\n  9 passed, 0 failed"),
    ]),
    turn(3, "assistant", [{ item: "Prose", text: ANSWER }]),
  ];
}

async function mockView(page: Page): Promise<void> {
  const turns = makeTurns();
  const gen = `${Math.floor(Date.now() / 1000) - 30}-${turns.length}`;
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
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
}

interface TermSeam {
  __kbTerm: { rows: number; buffer: { active: { baseY: number; getLine(y: number): { translateToString(t: boolean): string } | undefined } } };
}

async function openView(page: Page): Promise<void> {
  await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX });
  await mockView(page);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  // The whole stream, prompt box included, is on screen before the view is asked for.
  await expect
    .poll(
      () =>
        page.evaluate(() => {
          // The panel's own test seam: the xterm instance on the host element.
          const host = document.querySelector("[data-kb-term]") as unknown as TermSeam;
          const t = host.__kbTerm;
          const b = t.buffer.active;
          let out = "";
          for (let r = 0; r < t.rows; r += 1) out += `${b.getLine(b.baseY + r)?.translateToString(true) ?? ""}\n`;
          return out;
        }),
      { timeout: 20_000 },
    )
    .toContain("mode line");
  await awaitFitSettled(page);
  await pressTermMoreRow(page, "kb-term-conversation");
  await expect(page.locator(VIEW)).toBeVisible({ timeout: 10_000 });
}

// Reviewer preview pictures, written only on the manual golden-regeneration run (CI uploads __snapshots__/); never compared.
async function preview(page: Page, info: TestInfo, name: string): Promise<void> {
  if (process.env.UPDATE_SNAPSHOTS !== "true") return;
  await page.screenshot({ path: join(__dirname, "__snapshots__", "_preview", `${name}-${info.project.name}.png`) });
}

test.describe("CVRICH1 dialect desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  // The server contract the mermaid figure stands on: its frame is `sandbox="allow-scripts"`, so it has an
  // opaque origin and its module graph is a CORS-mode load (Origin: null) of the daemon's own hashed assets.
  test("the sketch frame's entry script is served to an opaque origin (access-control-allow-origin: *)", async ({ request }) => {
    const html = await request.get(`${BASE}/sketch.html`);
    expect(html.status()).toBe(200);
    const tags = (await html.text()).match(/<script\b[^>]*>/g) ?? [];
    const entry = tags.filter((t) => /\btype="module"/.test(t)).map((t) => /\bsrc="([^"]+)"/.exec(t)?.[1]).find(Boolean);
    expect(entry, "sketch.html names a module entry script").toBeTruthy();
    const js = await request.get(new URL(entry!, BASE).toString(), { headers: { Origin: "null" } });
    expect(js.status()).toBe(200);
    expect(js.headers()["access-control-allow-origin"]).toBe("*");
  });

  test("the work fold, Thinking, directives, figures and math render and behave", async ({ page }, info) => {
    const errors: string[] = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    await openView(page);
    const view = page.locator(VIEW);
    const prose = view.locator('[data-testid="convview-item"][data-kb-kind="claude"]');

    // ---- the default view: ONE Worked row for both turns of work, then the answer ----
    const work = page.locator(WORK);
    await expect(work).toHaveCount(1);
    await expect(work).toHaveAttribute("aria-expanded", "false");
    await expect(work).toContainText("Worked");
    await expect(work).toContainText("5 steps");
    await expect(work).toContainText("3 tool calls, 1 shell command, 1 thought");
    await expect(work).toContainText("1 failed");
    await expect(page.locator(FOLD)).toHaveCount(0);
    // The turn that lies wholly inside the folded run shows nothing, not even its head.
    await expect(page.locator(`[data-turn="${idOf(2)}"]`)).toHaveCount(0);
    await expect(prose).toContainText(INTRO);
    await expect(page.locator('[data-testid="convview-foldwork"]')).toHaveAttribute("aria-pressed", "true");
    await page.locator(SCROLL).evaluate((e) => {
      e.scrollTop = 0;
    });
    await preview(page, info, "convview-dialect-folded");

    // A click opens the run into one fold line per step; a second click folds them again.
    await work.click();
    await expect(work).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator(FOLD)).toHaveCount(5);
    expect(await page.locator(FOLD).evaluateAll((els) => els.map((e) => e.getAttribute("data-kb-kind")))).toEqual(["thinking", "tools", "tools", "tools", "shell"]);
    await expect(page.locator(`[data-turn="${idOf(2)}"]`)).toHaveCount(1);
    await work.click();
    await expect(work).toHaveAttribute("aria-expanded", "false");
    await expect(page.locator(FOLD)).toHaveCount(0);

    // The toolbar toggle turns the grouping off (a stored `false`) and back on (the key removed).
    const foldWork = page.locator('[data-testid="convview-foldwork"]');
    await foldWork.click();
    await expect(foldWork).toHaveAttribute("aria-pressed", "false");
    await expect(work).toHaveCount(0);
    await expect(page.locator(FOLD)).toHaveCount(5);
    expect(await page.evaluate((k) => window.localStorage.getItem(k), FOLD_WORK_KEY)).toBe("false");
    await foldWork.click();
    await expect(work).toHaveCount(1);
    await expect(page.locator(FOLD)).toHaveCount(0);
    expect(await page.evaluate((k) => window.localStorage.getItem(k), FOLD_WORK_KEY)).toBeNull();

    // ---- Thinking: the fifth kind chip, folded by default; opened, the thought stands outside the run ----
    expect(await page.locator('[data-testid^="convview-kind-"]').evaluateAll((els) => els.map((e) => e.getAttribute("data-kb-chip")))).toEqual([
      "mine",
      "claude",
      "thinking",
      "shell",
      "tools",
    ]);
    const thinkingChip = page.locator('[data-testid="convview-kind-thinking"]');
    await expect(thinkingChip).toHaveAttribute("aria-label", "Thinking, 1, folded");
    const thought = view.locator('[data-testid="convview-item"][data-kb-kind="thinking"]');
    await expect(thought).toHaveCount(0);
    await thinkingChip.click();
    await expect(thinkingChip).toHaveAttribute("aria-pressed", "true");
    await expect(thought).toContainText(THINKING);
    await expect(work).toContainText("4 steps");
    await thinkingChip.click();
    await expect(thought).toHaveCount(0);
    await expect(work).toContainText("5 steps");

    // ---- math: the lazy chunk arrives and both formulas are typeset; a shell dollar stays text ----
    await expect(prose.locator(".katex")).toHaveCount(2, { timeout: 15_000 });
    await expect(prose.locator(".katex").first()).toBeVisible();
    await expect(prose.locator(".katex-display")).toHaveCount(1);
    await expect(prose.locator(".katex-error")).toHaveCount(0);
    await expect(prose).not.toContainText("$x^2$");
    await expect(prose).toContainText(SHELL_LINE);

    // ---- a fold: closed until its summary is clicked ----
    const details = prose.locator('[data-testid="convmd-details"]');
    const summary = details.locator('[data-testid="convmd-summary"]');
    await expect(summary).toContainText(DETAILS_TITLE);
    await expect(summary).toHaveAttribute("aria-expanded", "false");
    await expect(details.locator(".kb-cvmd__detailsbody")).toHaveCount(0);
    await expect(details).not.toContainText(DETAILS_BODY);
    await summary.click();
    await expect(summary).toHaveAttribute("aria-expanded", "true");
    await expect(details.locator(".kb-cvmd__detailsbody")).toBeVisible();
    await expect(details.locator(".kb-cvmd__detailsbody")).toContainText(DETAILS_BODY);

    // ---- tabs: the first panel shows; a click and ArrowLeft on the strip switch panels ----
    const tabs = prose.locator('[data-testid="convmd-tabs"]');
    const tab = tabs.locator('[role="tab"]');
    const panel = tabs.locator('[role="tabpanel"]');
    await expect(tab).toHaveText(["Before", "After"]);
    await expect(tab.nth(0)).toHaveAttribute("aria-selected", "true");
    await expect(panel).toContainText(TAB_A);
    await expect(tabs).not.toContainText(TAB_B);
    await tab.nth(1).click();
    await expect(tab.nth(1)).toHaveAttribute("aria-selected", "true");
    await expect(tab.nth(0)).toHaveAttribute("aria-selected", "false");
    await expect(panel).toContainText(TAB_B);
    await tab.nth(1).press("ArrowLeft");
    await expect(tab.nth(0)).toHaveAttribute("aria-selected", "true");
    await expect(tab.nth(1)).toHaveAttribute("aria-selected", "false");
    await expect(panel).toContainText(TAB_A);
    await expect(tabs).not.toContainText(TAB_B);

    // ---- callouts: the `:::note` form and the `> [!WARNING]` quote form are the same box ----
    const note = prose.locator('[data-testid="convmd-callout"][data-kind="note"]');
    await expect(note).toContainText("Cache keys");
    await expect(note).toContainText(NOTE_BODY);
    const warning = prose.locator('[data-testid="convmd-callout"][data-kind="warning"]');
    await expect(warning).toContainText("Warning");
    await expect(warning).toContainText(WARNING_BODY);
    await expect(prose.locator("blockquote")).toHaveCount(0);

    // ---- columns sit side by side at this width ----
    const column = prose.locator('[data-testid="convmd-columns"] .kb-cvmd__column');
    await expect(column).toHaveCount(2);
    await column.first().scrollIntoViewIfNeeded();
    await expect(async () => {
      const [left, right] = await boxesOfAll(column);
      expect(Math.abs(left.y - right.y)).toBeLessThanOrEqual(2);
      expect(right.x).toBeGreaterThanOrEqual(left.x + left.width - 0.5);
    }).toPass(SETTLE);

    // ---- steps carry their state; stats are tiles ----
    const step = prose.locator('[data-testid="convmd-steps"] .kb-cvmd__step');
    expect(await step.evaluateAll((els) => els.map((e) => e.getAttribute("data-state")))).toEqual(["done", "failed", "pending"]);
    await expect(step.locator(".kb-cvmd__stepbody")).toHaveText(["add the ready mark", "clear it on deploy", "switch the readers"]);
    const stat = prose.locator('[data-testid="convmd-stats"] .kb-cvmd__stat');
    await expect(stat).toHaveCount(3);
    await expect(stat.nth(0).locator(".kb-cvmd__statval")).toHaveText("42");
    await expect(stat.nth(0).locator(".kb-cvmd__statlabel")).toHaveText("checks passed");
    await expect(stat.nth(2).locator(".kb-cvmd__statwas")).toHaveText("12 ms");
    await stat.first().scrollIntoViewIfNeeded();
    await expect(async () => {
      const [tileA, tileB] = await boxesOfAll(stat);
      expect(Math.abs(tileA.y - tileB.y)).toBeLessThanOrEqual(2);
      expect(tileB.x).toBeGreaterThanOrEqual(tileA.x + tileA.width - 0.5);
    }).toPass(SETTLE);

    // ---- the svg fence is an image: decoded, themed, and none of its markup or script is in the page ----
    const svgFig = prose.locator('[data-testid="convfig"][data-kind="svg"]');
    const img = svgFig.locator('[data-testid="convfig-img"]');
    await svgFig.scrollIntoViewIfNeeded();
    await expect(img).toBeVisible();
    await expect.poll(() => img.evaluate((e) => (e as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
    const src = (await img.getAttribute("src")) ?? "";
    expect(src.startsWith("data:image/svg+xml")).toBe(true);
    // The view's palette travels inside the image (it cannot see the page's styles).
    expect(decodeURIComponent(src)).toContain("svg{color:");
    await expect(svgFig.locator('[data-testid="convfig-source"]')).toHaveAttribute("aria-pressed", "false");
    await expect(svgFig.locator('[data-testid="convfig-copy"]')).toBeVisible();
    await expect(svgFig.locator('[data-testid="convfig-expand"]')).toHaveCount(0);
    const leaked = await page.evaluate(
      ({ id, flag }) => ({
        inlineSvg: document.querySelectorAll(`[id="${id}"]`).length,
        scripts: Array.from(document.querySelectorAll("script")).filter((s) => (s.textContent ?? "").includes(flag)).length,
        ran: flag in window,
      }),
      { id: SVG_ID, flag: SVG_FLAG },
    );
    expect(leaked).toEqual({ inlineSvg: 0, scripts: 0, ran: false });

    // ---- the mermaid fence is drawn in the sandboxed frame once it has been on screen ----
    const mermaidFig = prose.locator('[data-testid="convfig"][data-kind="mermaid"]');
    await mermaidFig.scrollIntoViewIfNeeded();
    const holder = mermaidFig.locator('[data-testid="convfig-frame"]');
    const frame = holder.locator("iframe");
    await expect(frame).toHaveCount(1);
    // EXACTLY "allow-scripts": no allow-same-origin, so the frame has an opaque origin.
    await expect(frame).toHaveAttribute("sandbox", "allow-scripts");
    await expect(frame).toHaveAttribute("src", "/sketch.html");
    // The frame starts at the 48 px placeholder height and takes the height its drawing reports.
    await expect.poll(() => frame.evaluate((e) => e.getBoundingClientRect().height), { timeout: 15_000 }).toBeGreaterThan(49);
    expect(await frame.evaluate((e) => e.getBoundingClientRect().height)).toBeLessThanOrEqual(481);
    await expect(mermaidFig.locator('[data-testid="convfig-copy"]')).toBeVisible();
    await expect(mermaidFig.locator('[data-testid="convfig-expand"]')).toHaveAttribute("aria-pressed", "false");
    // Source shows the fence text and keeps the frame (folded away, not unmounted).
    const source = mermaidFig.locator('[data-testid="convfig-source"]');
    await expect(mermaidFig.locator(".kb-cvmd__pre")).toHaveCount(0);
    await source.click();
    await expect(source).toHaveAttribute("aria-pressed", "true");
    await expect(mermaidFig.locator(".kb-cvmd__pre")).toContainText(MERMAID[0]);
    await expect(mermaidFig.locator(".kb-cvmd__pre")).toContainText(MERMAID[3].trim());
    await expect(holder).toHaveAttribute("data-off", "true");
    await expect(frame).toHaveCount(1);
    await source.click();
    await expect(source).toHaveAttribute("aria-pressed", "false");
    await expect(mermaidFig.locator(".kb-cvmd__pre")).toHaveCount(0);
    await expect(holder).not.toHaveAttribute("data-off", "true");

    // ---- everything open: the list never scrolls sideways ----
    await work.click();
    await expect(page.locator(FOLD)).toHaveCount(5);
    await expect(summary).toHaveAttribute("aria-expanded", "true");
    await mermaidFig.evaluate((e) => e.scrollIntoView({ block: "start" }));
    await expect.poll(() => frame.evaluate((e) => e.getBoundingClientRect().height)).toBeGreaterThan(49);
    expect(await page.locator(SCROLL).evaluate((e) => e.scrollWidth <= e.clientWidth + 1)).toBe(true);
    await preview(page, info, "convview-dialect-open");

    expect(errors).toEqual([]);
  });
});
