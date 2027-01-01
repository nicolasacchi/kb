import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { openMore } from "./fixtures/phone-more";
import { agentsAnswer, mockAgents } from "./fixtures/agents-mock";
import { awaitFitSettled } from "./fixtures/term-fit";
import { act, mockKnowledge, openMemory } from "./fixtures/knowledge-tab";

// PHIN3: phone direct typing is on by default. This suite's subject is the composer / REST key
// path (and its pixel goldens), so it starts from the stored opt-out; a later init script that
// seeds the pref on (PHIN0 and friends) still wins because it runs after this one.
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    // Playwright runs this in every frame; one that may do nothing has no storage.
    if (window === window.top) window.localStorage.setItem("kb.term.phoneDirect", "0");
  });
});

// BSNAP -- visual baselines for the web terminal page over the fake-terminal
// harness: shell + header, the right rail (one shot per registered tab), the
// needs-you banner, and on a phone the sheet, key bar and Drive dock. Goldens
// are generated ONLY on CI (`workflow_dispatch update_snapshots=true`, see
// playwright.config.ts for the path template); nothing here is ever baselined
// on a developer machine.
// Every network read the page makes for a surface is
// mocked with synthetic values, and the clock is FIXED (Date only: pausing it
// would freeze the stream and the sheet, which run on timers).
// TERMUI: every desktop shot shows the small column of terminals at the left
// (84 px: nothing is stored for its width) and the title
// bar's state pill; `desktop-rail-mini` pins the right rail's 44 px strip.

// Tighter than the config-wide 0.02, like spa-visual.
const MAX_DIFF = 0.01;
// A fixed instant (unix seconds) every mocked age is measured from.
const T0 = 1_760_000_000;
const VIEWER = "ws-e2eviewer01";
// The desktop panel is `[data-kb-term]`; the phone view is `[data-kb-term-viewport]`.
const VP_DESKTOP = "[data-kb-term]";
const VP_PHONE = "[data-kb-term-viewport]";
const id = (t: string) => `[data-testid="${t}"]`;

const HIDE_CURSOR = `
  *, *::before, *::after { caret-color: transparent !important; animation: none !important; transition: none !important; }
  /* The StatusPill is a fixed bottom-right overlay that comes and goes. It is HIDDEN, not masked: a mask rectangle at its fixed position would paint over the phone Drive composer and key bar this suite exists to pin. */
  .pill-container { display: none !important; }
  .xterm-cursor-layer, .xterm-cursor, .xterm-helper-textarea { visibility: hidden !important; }
  /* Phone pane text: two same-commit CI runs differed by a one-pixel column of glyph antialiasing in the phone DOM renderer. The text layers are made invisible IN PLACE (layout kept) instead of masked: the phone viewport element is as tall as the whole buffer and reaches above the header, so a mask rectangle on it (or on .xterm-screen) painted over the title, switcher and close row. */
  [data-kb-term-viewport] .xterm-rows, [data-kb-term-viewport] .xterm-decoration-container, [data-kb-term-viewport] canvas { visibility: hidden !important; }
`;

async function json(page: Page, url: string | RegExp, body: unknown): Promise<void> {
  await page.route(url, (r) => r.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) }));
}

const convRow = (n: number, pending: boolean) => ({
  n,
  id: `t-0000000000${String(n).padStart(2, "0")}`,
  ts: null,
  prompt: `synthetic prompt ${n}`,
  answer: pending ? null : `synthetic answer ${n}`,
  asks: pending ? [{ kind: "ask", q: "Synthetic pending question?", options: ["alpha", "beta"], answer: null, pending: true }] : [],
  commits: [],
  files_touched: 0,
  errors: 0,
  subagents: { n: 0, errors: 0 },
});

const slateBase = (seq: number, kind: string, over: Record<string, unknown> = {}) => ({
  seq,
  id: `p${seq}`,
  kind,
  line: `synthetic ${kind} ${seq}`,
  who: { origin: "agent", harness: "claude", session_short: "zzzz", tag: "claude/zzzz" },
  age_secs: 240,
  tier: "whole",
  marks: 0,
  pinned: false,
  contested: false,
  body: null,
  marks_by: [],
  has_sketch: false,
  ...over,
});

/** Every read a rail tab or the needs banner makes, all synthetic and fixed. */
async function mockAll(page: Page, o: { blocked: boolean }): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    // The kept list is asked for only of a daemon that says it has a files corpus.
    const terminal = { ...(j.terminal as object | null), files: { kb: "files", federated: false } };
    await route.fulfill({ response: res, json: { ...j, terminal, terminal_admitted: true } });
  });
  await json(page, "**/api/kbs", [{ name: "mem", path: "/synthetic", doc_count: 1, last_index_at: null, code_url: null }]);
  await json(page, new RegExp(`/api/sessions/${SID}$`), {
    id: "synthetic",
    kb: "mem",
    artifact_id: "synthetic",
    session_id: SID,
    started_at: T0 - 900,
    ended_at: T0 - 120,
    source_relative: "sessions/synthetic-visual.html",
    project_slug: "demo",
    memory_ids: [],
    segment_chain: [],
    continued_in: [],
    checks: [{ label: "tests", cmd: "just ci", runners: [], outcome: "pass", text: "passed", after_last_edit: true }],
    evidence: {
      verdict: "verified",
      phrase: "Verified: tests passed after the last edit",
      checks_total: 1,
      checks_after_edit: 1,
      edits_ignored: 0,
      uncommitted: false,
    },
  });
  // Conversation: 24 rows; the last one is the pending question. capture_gen is
  // newer than the block so the banner takes its text from the capture.
  const rows = Array.from({ length: 24 }, (_, i) => convRow(i + 1, i === 23));
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    const url = new URL(route.request().url());
    if (url.searchParams.get("fields") !== "conversation") return route.fallback();
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        grammar: "session-view/1",
        session_id: SID,
        kb: "mem",
        artifact_id: "synthetic",
        turns_total: rows.length,
        conversation: { schema: "conversation/1", total: rows.length, from: 1, next_cursor: null, capture_gen: `${T0 + 50}-24`, unchanged: false, rows },
      }),
    });
  });
  // Changes
  await json(page, `**/api/sessions/${SID}/files`, {
    files: [
      { path: "src/alpha.ts", basename: "alpha.ts", action: "edit", in_corpus: false, via_subagent: false },
      { path: "docs/beta.md", basename: "beta.md", action: "write", in_corpus: false, via_subagent: true },
      { path: "src/gamma.ts", basename: "gamma.ts", action: "read", in_corpus: false, via_subagent: false },
    ],
  });
  await json(page, `**/api/sessions/${SID}/commits`, {
    commits: [
      { kind: "commit", sha: "abc1234def5678", subject: "synthetic first commit", resolved: true, trailers: [] },
      { kind: "commit", sha: "fedcba9876543", subject: "synthetic second commit", resolved: false, trailers: [] },
    ],
  });
  await json(page, "**/api/session-card?*", {
    schema: "kbc-session-card/1",
    sid: SID,
    now_unix: T0,
    commits: {
      available: true,
      total: 1,
      shown: 1,
      truncated: false,
      items: [{ repo: "synthetic", sha: "abc1234def5678", visible: true, confidence: "exact", via: "trailer", attributed_here: true }],
    },
  });
  // Board
  await json(page, /\/api\/slates\/demo\?view=board/, {
    slug: "demo",
    head_seq: 7,
    topics: [],
    folded_found_idea: 0,
    sections: {
      now: [slateBase(1, "now", { line: "synthetic now line" })],
      warn: [slateBase(2, "warn")],
      hand: [],
      ask: [slateBase(3, "ask", { line: "synthetic agent-to-agent ask", to: "claude" }), slateBase(4, "ask", { line: "synthetic question for the operator", to: "you", answers: 0 })],
      take: [slateBase(5, "take")],
      found_idea: [],
      tried: [],
    },
  });
  // Knowledge; the documents of the session are in Files, under "For you".
  await mockKnowledge(
    page,
    T0,
    (w) => {
      w.mems.orders.about.verdicts = [{ verdict: "not_here", project: "demo", by: "you", at: T0 - 600 }];
    },
    "demo",
  );
  await json(page, "**/api/kbs", [{ name: "mem", path: "/synthetic", doc_count: 1, last_index_at: null, code_url: null }]);
  await json(page, new RegExp(`/api/sessions/${SID}/memories`), {
    memories: [
      { id: "w", kb: "mem", title: "written", path: "/x", source_relative: "m/w.html", mtime_unix: T0 - 7200 },
      { id: "d", kb: "mem", title: "Synthetic plan", path: "/y", source_relative: "handoff/plan.html", mtime_unix: T0 - 600 },
      { id: "s", kb: "mem", title: "A synthetic saved memory", path: "/z", source_relative: "facts/s.md", kb_salience: 0.5, mtime_unix: T0 - 900 },
    ],
  });
  // Files: "For you" reads the turns view; a picture without a hash cannot be read, so it is not listed and nothing
  // asks for it.
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    const url = new URL(route.request().url());
    if (url.searchParams.get("fields") !== "turns") return route.fallback();
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        grammar: "session-view/1",
        session_id: SID,
        turns: [{ id: "t-000000000001", ts: new Date((T0 - 600) * 1000).toISOString(), items: [{ item: "Image", mime: "image/png", sha256: null }] }],
      }),
    });
  });
  // The project has no other copy, so the Changes tab says nothing about copies.
  const main = { id: "00000000000000aa", name: "synthetic", folder: "/work/synthetic", main: true, own: true, branch: "main", committed_at: T0 - 3600 };
  await json(page, `**/api/terms/${TERM_ID}/copies`, { state: "listed", copies: [main], more: 0 });
  // The folder, what was changed in it, and what is attached to the terminal: one row each.
  await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
    const q = new URL(route.request().url()).searchParams;
    const file = { kind: "file", bytes: 5, mtime_unix: T0 - 3600, hidden: false };
    const cut = { truncated: false, skipped: 0 };
    const body =
      q.get("recent") === "1"
        ? { since_unix: T0 - 900, entries: [{ path: "out.txt", name: "out.txt", bytes: 5, mtime_unix: T0 - 3600 }], ...cut }
        : q.get("root") === "up"
          ? { root: "up", dir: "/run/synthetic/up", entries: [{ ...file, name: "111111111111-report.txt" }], ...cut }
          : { root: "cwd", dir: "/work/synthetic", entries: [{ ...file, name: "out.txt" }], ...cut };
    await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  });
  // Kept in kb: one that is attached here (and so is not listed again) and one of another terminal, fixed.
  await json(page, "**/api/terms/files/kept*", {
    items: [
      { id: "kept000000000001", name: "report.txt", size: 2048, kept_at: T0 - 7200, term_id: TERM_ID, mime: "text/plain", sha256: "1".repeat(64), stub_rel: "u/report.html", indexed: true },
      { id: "kept000000000002", name: "diagram.png", size: 40960, kept_at: T0 - 86400, term_id: "t-synthetic-other", mime: "image/png", sha256: "2".repeat(64), stub_rel: "u/diagram.html", indexed: false },
    ],
    next_cursor: null,
    kb: "files",
  });
  // Now + the needs banner (same live-status read). The conversation capture
  // above is newer than the block, so the banner shows its pending question.
  const live = {
    session_id: SID,
    harness: "claude",
    holder: "agent",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: T0 - 120,
    since_secs: 120,
    resume: "claude -r synthetic",
    term: TERM_ID,
    blocked: o.blocked,
    ...(o.blocked ? { blocked_tool: "Bash", blocked_since_unix: T0 - 90, detail_reason: "Synthetic permission needed" } : {}),
    last_tool: "Edit",
    last_tool_at: T0 - 20,
    status: { model: "claude-opus-4-8", context_pct: 41 },
  };
  await json(page, "**/api/sessions/live-status", { sessions: [live] });
  await json(page, new RegExp(`/api/sessions/${SID}/card$`), {
    schema: "kb-session-card/1",
    session_id: SID,
    // The card names the project the mocked detail names: the rail reads it off the card (the board, the queue).
    summary: { available: true, display_name: "synthetic", harness: "claude", project_slug: "demo", active_secs: 300, started_at: T0 - 900, ended_at: T0 - 300 },
    outcome: { available: true, last_assistant_text: "synthetic final answer", verdict: "not_extracted", checks: [], not_committed: null },
    children: { available: true, total: 1 },
    stats: {
      available: true,
      model: "claude-opus-4-8",
      stats: {
        input_tokens: 1000, output_tokens: 2000, cache_read_tokens: 3000, cache_write_tokens: 400, cache_hit_ratio: 0.75,
        turns: 2, tool_calls: 5, assistant_messages: 4, usage_conflicts: 0, usage_schema_unknown: 0,
        context_tokens: 50000, cost_usd: null,
        time: { wall_secs: 600, active_secs: 300, turns_timed: 2, turn_mean_secs: 30, turn_median_secs: 30, turn_max_secs: 40, turn_source: "timestamps", wait_secs: null, wait_gaps: 0, wait_median_secs: null, wait_gaps_excluded: 0, pending_ask: false, clock_regressions: 0 },
      },
    },
  });
}

type Open = {
  blocked?: boolean;
  drive?: boolean;
  theme?: "dark" | "light";
  rail?: "open" | "mini" | "closed";
  tab?: string;
  /** The board of `mockBusyBoard`. */
  busyBoard?: boolean;
  /** Extra `installFakeTerminal` options (exitCode, tailText, ...). */
  fake?: Record<string, unknown>;
  /** The pane phase to wait for before the buffer settles (default "live"). */
  expectPhase?: string;
};

const OTHER = "synthetic-other";

/** NOW2: a board with two questions for the operator, what another terminal took, and two of his notes. */
async function mockBusyBoard(page: Page): Promise<void> {
  const row = (over: Record<string, unknown>) => ({
    cwd: "/synthetic", started_unix: T0 - 7200, resume_sid: null, pane_pid: 1, cols: 120, rows: 40, bracket_paste_flag: false, pane_dead: false, exit_code: null,
    grid_owner: null, conf_version: 1, anchor_pid: null, stale: false, state: "working", blocked: false, ...over,
  });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const terms = [row({ id: TERM_ID, harness: "claude", session_id: SID }), row({ id: "t-took", harness: "omp", session_id: OTHER, pane_pid: 2 }), row({ id: "t-plain", harness: "claude", session_id: null, pane_pid: 3 })];
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms }) });
  });
  const agent = (harness: string, sid: string) => ({ origin: "agent", harness, session_id: sid, session_short: sid.slice(0, 4), tag: `${harness}/${sid.slice(0, 4)}` });
  const you = { origin: "human", harness: "spa", session_short: "", tag: "you" };
  const ask = { to: "you", waits_for_you: true };
  await json(page, /\/api\/slates\/demo\?view=board/, {
    slug: "demo",
    head_seq: 9,
    topics: [],
    folded_found_idea: 0,
    sections: {
      now: [],
      hand: [],
      found_idea: [],
      tried: [],
      ask: [
        slateBase(3, "ask", { ...ask, who: agent("claude", SID), line: "which page goes first? going with the short one, ok, or the long one?" }),
        slateBase(4, "ask", { ...ask, who: agent("omp", "synthetic-gone"), age_secs: 3 * 86_400, author_ended: true, body: "The rest of the question.", line: "free shipping from 50 or from 80? default: 50" }),
      ],
      take: [slateBase(5, "take", { who: agent("omp", OTHER), age_secs: 7200, liveness: "live", subject: "shop/order.ts", line: "the total with two discounts" })],
      warn: [
        slateBase(6, "warn", { who: you, age_secs: 9 * 86_400, line: "The test server is slow: run one test at a time." }),
        slateBase(7, "warn", { who: you, age_secs: 7200, line: "Do not touch the live shop until Friday." }),
      ],
    },
  });
}

/** Mock, fix the clock, open the terminal page and wait until it is still. */
async function openTerminal(page: Page, layout: "desktop" | "phone", o: Open = {}): Promise<Awaited<ReturnType<typeof installFakeTerminal>>> {
  await page.clock.setFixedTime(T0 * 1000);
  // The desktop pictures show the terminal as a reader meets it: a free grid that the opening panel fits to
  // its window (the fake follows that take), at the chosen text size, and not a 120x40 grid shrunk into the
  // box. The phone never fits by itself: its grid stays the fake's own.
  const followed = layout === "desktop";
  const stats = await installFakeTerminal(page, {
    total: 300,
    seedLines: 100,
    ...(followed ? { drive: true, followTakes: true, gridOwner: null } : {}),
    ...(o.drive ? { drive: true, viewer: VIEWER } : {}),
    ...(o.fake ?? {}),
  });
  await mockAll(page, { blocked: o.blocked ?? false });
  if (o.busyBoard) await mockBusyBoard(page);
  await page.addInitScript(
    ([theme, rail, tab]) => {
      if (window !== window.top) return;
      localStorage.setItem("kb:prefs", JSON.stringify({ theme }));
      localStorage.setItem("kb-term-rail-open", rail === "closed" ? "0" : "1");
      // The right rail's visible mode: the 44 px strip when "1" (it applies whenever the rail is not closed).
      localStorage.setItem("kb-term-rail-mini", rail === "mini" ? "1" : "0");
      if (tab) localStorage.setItem("kb-term-rail-tab", tab);
    },
    [o.theme ?? "dark", o.rail ?? "open", o.tab ?? ""] as const,
  );
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(page.locator(id("term-shell"))).toHaveAttribute("data-kb-term-layout", layout, { timeout: 20_000 });
  await page.addStyleTag({ content: HIDE_CURSOR });
  const VP = layout === "phone" ? VP_PHONE : VP_DESKTOP;
  await expect(page.locator(VP)).toBeVisible({ timeout: 20_000 });
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", o.expectPhase ?? "live", { timeout: 30_000 });
  // Wait for the buffer (phone: length / viewport / base; desktop: applied
  // stream offset) to stop moving.
  const attr = async (n: string) => (await page.locator(VP).getAttribute(`data-kb-term-${n}`)) ?? "";
  const sigNow = async () =>
    layout === "phone" ? `${await attr("len")}/${await attr("vy")}/${await attr("base")}` : `${await attr("offset")}/${await attr("resets")}`;
  let last = "";
  let since = Date.now();
  for (let i = 0; i < 200; i += 1) {
    await page.waitForTimeout(50);
    const sig = await sigNow();
    if (sig !== last) {
      last = sig;
      since = Date.now();
    } else if (Date.now() - since >= 400) break;
  }
  // A live desktop terminal: the picture is taken after that one fit, never in the middle of it.
  if (followed && (o.expectPhase ?? "live") === "live") {
    await expect.poll(() => stats.drive.filter((c: { op: string }) => c.op === "take-size").length, { timeout: 15_000 }).toBe(1);
    await awaitFitSettled(page);
  }
  return stats;
}

async function settle(page: Page): Promise<void> {
  await page.evaluate(() => document.fonts.ready);
  await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
  await page.waitForTimeout(500);
}

/** Masks: values that move with wall time or daemon state, not with styling. */
function masks(page: Page, times: Locator = page.locator("time")): Locator[] {
  return [
    // Phone pane text is hidden in place by HIDE_CURSOR (not masked): the phone
    // shots pin the chrome (header, sheet, key bar, dock), not pane text.
    // Daemon-status indicator in the Spine follows what earlier specs left behind.
    page.locator(".kb-statusind"),
    // Any rendered <time> is a relative age.
    times,
  ];
}

/** `times`: of a layer over the page its own, or the masks of what is behind it would be drawn over it. */
async function shot(page: Page, name: string, times: Locator = page.locator("time")): Promise<void> {
  await settle(page);
  // A banner or a focused row can scroll the page; every golden starts at the top.
  await page.evaluate(() => {
    window.scrollTo(0, 0);
    // The shell may sit in a scrolling app container (the Spine is sticky above it).
    for (let el = document.querySelector<HTMLElement>('[data-testid="term-shell"]'); el; el = el.parentElement) el.scrollTop = 0;
    document.scrollingElement?.scrollTo(0, 0);
  });
  await page.waitForTimeout(100);
  await expect(page).toHaveScreenshot(name, { maxDiffPixelRatio: MAX_DIFF, mask: masks(page, times) });
}

const TABS = ["conversation", "changes", "knowledge", "files", "now"] as const;

test.describe("BSNAP terminal page (desktop 1280x720)", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test("shell and header, rail closed", async ({ page }) => {
    await openTerminal(page, "desktop", { rail: "closed" });
    await expect(page.locator(id("term-rail-toggle"))).toHaveAttribute("aria-expanded", "false");
    await shot(page, "desktop-shell-closed.png");
  });

  test("shell and header, light theme", async ({ page }) => {
    await openTerminal(page, "desktop", { theme: "light", rail: "closed" });
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
    await shot(page, "desktop-shell-light.png");
  });

  for (const tab of TABS) {
    test(`rail tab ${tab}`, async ({ page }) => {
      await openTerminal(page, "desktop", { tab });
      await page.locator(id(`term-tab-${tab}`)).click();
      await expect(page.locator(id(`term-tab-${tab}`))).toHaveAttribute("aria-selected", "true");
      await expect(page.locator(id("term-rail-toggle"))).toHaveAttribute("aria-expanded", "true");
      await shot(page, `desktop-rail-${tab}.png`);
    });
  }

  test("files tab: For you, light", async ({ page }) => {
    await openTerminal(page, "desktop", { theme: "light", tab: "files" });
    await expect(page.locator(id("foryou-row"))).toHaveCount(2, { timeout: 20_000 });
    await shot(page, "desktop-rail-files-light.png");
  });

  for (const theme of ["dark", "light"] as const) {
    test(`files tab: You sent, and Add open, ${theme}`, async ({ page }) => {
      await openTerminal(page, "desktop", { theme, tab: "files", fake: { fileDelete: true } });
      await page.locator("#files-list-sent").click();
      await expect(page.locator(id("sent-row"))).toHaveCount(1, { timeout: 20_000 });
      await page.locator(id("files-add")).click();
      await shot(page, theme === "dark" ? "desktop-rail-files-sent.png" : "desktop-rail-files-sent-light.png");
    });
  }

  test("files tab: a web page of the folder, drawn, light", async ({ page }) => {
    await openTerminal(page, "desktop", { theme: "light", tab: "files" });
    const entry = { name: "report.html", kind: "file", bytes: 120, mtime_unix: T0 - 3600, hidden: false };
    await page.route(`**/api/terms/${TERM_ID}/ls?root=cwd*`, (r) => r.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ root: "cwd", dir: "/work/synthetic", entries: [entry], truncated: false, skipped: 0 }) }));
    await page.route(`**/api/terms/${TERM_ID}/file?*`, (r) => r.fulfill({ status: 200, contentType: "application/octet-stream", body: "<!doctype html><title>Synthetic</title><h1>Synthetic report</h1><p>One line of a page.</p>" }));
    await page.locator(id("files-all")).click();
    await page.locator(`${id("files-entry")} [data-act="name"]`).click({ timeout: 20_000 });
    await expect(page.frameLocator(id("see-page")).getByRole("heading", { name: "Synthetic report" })).toBeVisible({ timeout: 20_000 });
    await shot(page, "desktop-files-page-light.png", page.locator("dialog[open] time"));
  });

  test("files tab: all files of the project, one open", async ({ page }) => {
    await openTerminal(page, "desktop", { tab: "files" });
    await page.route(`**/api/terms/${TERM_ID}/file?*`, (r) => r.fulfill({ status: 200, contentType: "application/octet-stream", body: "synthetic line one\nsynthetic line two\n" }));
    await page.locator(id("files-all")).click();
    await page.locator(`${id("files-entry")} [data-act="name"]`).click({ timeout: 20_000 });
    await expect(page.locator(id("see-body"))).toContainText("synthetic line two", { timeout: 20_000 });
    await shot(page, "desktop-files-project.png", page.locator("dialog[open] time"));
  });

  // KNOW2: an open memory with its answers, one that is set aside, and the list of those.
  for (const theme of ["dark", "light"] as const) {
    test(`knowledge tab: a memory is open, ${theme}`, async ({ page }) => {
      await openTerminal(page, "desktop", { theme, tab: "knowledge" });
      const row = await openMemory(page, "port");
      await act(row, "not").click();
      await shot(page, `desktop-knowledge-open-${theme}.png`);
    });
  }
  test("knowledge tab: set aside, and the list of those", async ({ page }) => {
    await openTerminal(page, "desktop", { tab: "knowledge" });
    const row = await openMemory(page, "port");
    await act(row, "not").click();
    await act(row, "wrong").click();
    await expect(page.getByRole("button", { name: "Set aside 2" })).toBeVisible();
    await shot(page, "desktop-knowledge-wrong.png");
    await page.getByRole("button", { name: "Set aside 2" }).click();
    await expect(page.locator(`${id("kn-aside-rows")} ${id("kn-row")}`)).toHaveCount(2);
    await shot(page, "desktop-knowledge-aside.png");
  });

  // AGENTVIEW: the Agents tab with a workflow at work, and one agent of each end at a glance. The list and the page of an
  // agent carry their own clock (`as_of_unix`), and the page's stands still: every time in them is fixed.
  for (const theme of ["dark", "light"] as const) {
    test(`agents tab: a workflow at work, ${theme}`, async ({ page }) => {
      await mockAgents(page, agentsAnswer("workflow-open"));
      await openTerminal(page, "desktop", { theme, tab: "agents" });
      await expect(page.locator(id("agent-row"))).toHaveCount(6, { timeout: 20_000 });
      await shot(page, `desktop-agents-list-${theme}.png`);
    });
    test(`agents tab: an agent that finished, ${theme}`, async ({ page }) => {
      await mockAgents(page, agentsAnswer("workflow-open"));
      await openTerminal(page, "desktop", { theme, tab: "agents" });
      await page.locator(id("agents-finished")).first().click({ timeout: 20_000 });
      await page.locator('[data-testid="agent-row"][data-state="finished"] [data-testid="agent-open"]').first().click();
      await expect(page.locator(id("agent-answer"))).toBeVisible();
      await shot(page, `desktop-agent-finished-${theme}.png`);
    });
  }
  test("agents tab: an agent that failed, and larger", async ({ page }) => {
    await mockAgents(page, agentsAnswer("workflow-open"));
    await openTerminal(page, "desktop", { tab: "agents" });
    await page.locator('[data-testid="agent-row"][data-state="failed"] [data-testid="agent-open"]').click({ timeout: 20_000 });
    await expect(page.locator(id("agent-trouble"))).toBeVisible();
    await shot(page, "desktop-agent-failed.png");
    await page.locator(id("agent-larger")).click();
    await expect(page.locator(`${id("agent-large")} ${id("agent-asked-first")}`)).toBeVisible();
    await shot(page, "desktop-agent-large.png");
  });

  test("needs-you banner", async ({ page }) => {
    await openTerminal(page, "desktop", { blocked: true });
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await expect(page.locator(id("needs-you"))).toBeVisible({ timeout: 25_000 });
    await shot(page, "desktop-needs-banner.png");
  });

  // TERMUI: the right rail shrunk to its 44 px strip (state, context ring, the six tab icons, Hide).
  test("rail shrunk to the mini strip", async ({ page }) => {
    await openTerminal(page, "desktop", { rail: "mini" });
    await expect(page.locator(id("term-shell"))).toHaveAttribute("data-rail", "mini");
    await expect(page.locator(id("mini-state"))).toHaveAttribute("data-run", "working", { timeout: 25_000 });
    await expect(page.locator(id("mini-context"))).toContainText("41");
    await expect(page.getByRole("tabpanel")).toHaveCount(0);
    await shot(page, "desktop-rail-mini.png");
  });

  // TIDY2: the two state cards the design called for, over the dimmed frozen pane.
  test("reconnecting overlay", async ({ page }) => {
    const stats = await openTerminal(page, "desktop", { rail: "closed" });
    stats.refuse(503);
    stats.dropNow();
    const card = page.locator('[data-testid="kb-term-overlay"][data-overlay="reconnecting"]');
    await expect(card).toBeVisible({ timeout: 20_000 });
    // The header caption's width decides which chips show: wait for its lasting form, without a reason.
    await expect(page.locator(id("kb-term-caption"))).toHaveText(/^in \d+s$/, { timeout: 20_000 });
    await page.addStyleTag({ content: FIXED_CAPTION });
    await shot(page, "desktop-overlay-reconnecting.png");
  });

  test("ended overlay with Restart and Back", async ({ page }) => {
    await openTerminal(page, "desktop", { rail: "closed", expectPhase: "ended", fake: { exitCode: 3 } });
    const card = page.locator('[data-testid="kb-term-overlay"][data-overlay="ended"]');
    await expect(card).toBeVisible({ timeout: 30_000 });
    await expect(card.locator(id("kb-term-overlay-restart"))).toBeVisible();
    await expect(card.locator(id("kb-term-overlay-action"))).toBeVisible();
    await shot(page, "desktop-overlay-ended.png");
  });

  for (const theme of ["dark", "light"] as const) {
    test(`scripted ANSI colour frame, ${theme}`, async ({ page }) => {
      await openTerminal(page, "desktop", { theme, rail: "closed", fake: { total: 20, seedLines: 20, tailText: ANSI_TAIL } });
      await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
      await shot(page, `desktop-ansi-frame-${theme}.png`);
    });
  }
});

// TIDY2: the scripted ANSI frame (synthetic): 8 + 8 SGR foreground colours, bold, a 256-colour and a
// truecolor swatch. Plain ASCII glyphs only, so no font or width table is involved.
const ESC = "\u001b[";
const sgr = (codes: string, text: string) => `${ESC}${codes}m${text}${ESC}0m`;
const ANSI_TAIL = [
  "",
  "ANSI frame (synthetic)",
  Array.from({ length: 8 }, (_, i) => sgr(String(30 + i), `c${30 + i}`.padEnd(5))).join(""),
  Array.from({ length: 8 }, (_, i) => sgr(String(90 + i), `c${90 + i}`.padEnd(5))).join(""),
  sgr("1", "bold plain ") + sgr("1;31", "bold red ") + sgr("1;34", "bold blue"),
  Array.from({ length: 24 }, (_, i) => sgr(`48;5;${16 + i * 9}`, "  ")).join(""),
  Array.from({ length: 24 }, (_, i) => sgr(`48;2;${i * 10};${255 - i * 10};128`, "  ")).join(""),
  "done",
  "",
].join("\r\n");

// TERMSTYLES: one made-up sheet with all that a style has to carry, in every style. The page stays dark, so the
// light ones also show a terminal that wears another theme than the page. termStyles.contrast.test.ts holds the
// numbers; this is for the eye: a cursor, a selection or a dim word that is there but cannot be seen.
const STYLES = ["kb-classic", "github", "catppuccin", "solarized", "flexoki", "gruvbox", "modus"] as const;
const PICKED = "selected text";
/** Grounds a program lays under its own diff lines: truecolor, so no palette moves them. */
const BLOCKS = {
  light: { gone: "48;2;253;210;216", goneWord: "48;2;255;168;180", came: "48;2;199;225;203", cameWord: "48;2;105;219;124" },
  dark: { gone: "48;2;61;28;33", goneWord: "48;2;107;40;51", came: "48;2;24;52;33", cameWord: "48;2;35;92;52" },
} as const;
const styleSheet = (kind: "light" | "dark"): string => {
  const b = BLOCKS[kind];
  const cell = (codes: string) => sgr(codes, "   ");
  return [
    "",
    sgr("1", "Style sheet") + " (synthetic) " + sgr("36", "@@ -1,3 +1,3 @@"),
    sgr("31", "- let total = 0;") + "   " + sgr("32", "+ let total = 1;"),
    sgr(b.gone, "- let total = ") + sgr(b.goneWord, "0") + sgr(b.gone, ";") + "   " + sgr(b.came, "+ let total = ") + sgr(b.cameWord, "1") + sgr(b.came, ";"),
    sgr("35", "fn") + " " + sgr("34", "sum") + "(a: " + sgr("33", "u32") + ") { " + sgr("32", '"text"') + " } " + sgr("90", "// a comment"),
    `plain ${sgr("2", "dim")} ${sgr("1", "bold")} ${sgr("3", "italic")} ${sgr("4", "underline")} ${sgr("7", "inverse")} ${sgr("9", "struck")}`,
    Array.from({ length: 8 }, (_, i) => sgr(String(30 + i), `c${30 + i}`.padEnd(4))).join(""),
    Array.from({ length: 8 }, (_, i) => sgr(String(90 + i), `c${90 + i}`.padEnd(4))).join(""),
    Array.from({ length: 8 }, (_, i) => cell(String(40 + i))).join(""),
    Array.from({ length: 8 }, (_, i) => cell(String(100 + i))).join(""),
    Array.from({ length: 24 }, (_, i) => sgr(`48;5;${16 + i * 9}`, " ")).join(""),
    Array.from({ length: 24 }, (_, i) => sgr(`48;2;${i * 10};${230 - i * 10};128`, " ")).join(""),
    "\u250c\u2500\u2500\u252c\u2500\u2500\u2510 \u2591\u2592\u2593\u2588 \u2581\u2582\u2583\u2584\u2585\u2586\u2587\u2588",
    "\u2514\u2500\u2500\u2534\u2500\u2500\u2518 " + PICKED,
    "$ ",
  ].join("\r\n");
};

/** What the style picker stores, written by "another tab": the open terminal has to follow. */
async function wear(page: Page, kind: "light" | "dark", style: string): Promise<void> {
  await page.evaluate(
    ([mode, name]) => {
      localStorage.setItem("kb.term.colours", JSON.stringify({ mode, light: name, dark: name }));
      window.dispatchEvent(new StorageEvent("storage", { key: "kb.term.colours" }));
    },
    [kind, style] as const,
  );
}

type SheetTerm = {
  focus(): void;
  blur(): void;
  options: { theme?: Record<string, string> };
  select(column: number, row: number, length: number): void;
  buffer: { active: { length: number; getLine(y: number): { translateToString(trim: boolean): string } | undefined } };
};

for (const kind of ["light", "dark"] as const) {
  test.describe(`TERMSTYLES the sheet in every ${kind} style`, () => {
    const fake = { total: 20, seedLines: 20, tailText: styleSheet(kind) };
    /** This suite hides the cursor and the phone's text (HIDE_CURSOR); the sheet is about both. A hidden input cannot take the keyboard. */
    const SHOW = `.xterm-cursor-layer, .xterm-cursor, .xterm-helper-textarea, [data-kb-term-viewport] .xterm-rows, [data-kb-term-viewport] canvas { visibility: visible !important; }`;

    test.describe("desktop", () => {
      test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

      test("all seven, with a selection and the cursor", async ({ page }) => {
        await openTerminal(page, "desktop", { rail: "closed", fake });
        await page.addStyleTag({ content: SHOW });
        const found = await page.locator(VP_DESKTOP).evaluate((el, words) => {
          const term = (el as unknown as { __kbTerm: SheetTerm }).__kbTerm;
          term.focus();
          for (let y = term.buffer.active.length - 1; y >= 0; y -= 1) {
            const x = term.buffer.active.getLine(y)?.translateToString(true).indexOf(words) ?? -1;
            if (x < 0) continue;
            term.select(x, y, words.length);
            return true;
          }
          return false;
        }, PICKED);
        expect(found, "the sheet is in the terminal").toBe(true);
        const pane = page.locator(".kb-term__pane");
        const panel = page.locator(".kb-term");
        const typing = page.locator(".kb-term--typing");
        const drawn = new Set<string>();
        for (const style of STYLES) {
          await wear(page, kind, style);
          await expect(pane).toHaveAttribute("data-kb-term-look", kind);
          await settle(page);
          await expect(typing, "the terminal has the keyboard").toHaveCount(1);
          drawn.add(await page.locator(VP_DESKTOP).evaluate((el) => JSON.stringify((el as unknown as { __kbTerm: SheetTerm }).__kbTerm.options.theme)));
          // Soft: one style that changed does not hide the others.
          await expect.soft(panel).toHaveScreenshot(`desktop-sheet-${kind}-${style}.png`, { maxDiffPixelRatio: MAX_DIFF });
        }
        expect(drawn.size, "each style reached the terminal").toBe(STYLES.length);
        // Without the keyboard: the other selection colour, and the cursor as an outline.
        await page.locator(VP_DESKTOP).evaluate((el) => (el as unknown as { __kbTerm: SheetTerm }).__kbTerm.blur());
        await expect(typing).toHaveCount(0);
        await settle(page);
        await expect.soft(panel).toHaveScreenshot(`desktop-sheet-${kind}-unfocused.png`, { maxDiffPixelRatio: MAX_DIFF });
      });
    });

    test.describe("phone", () => {
      test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

      // Its renderer is another one. One style is enough: the colours come from the same place.
      test("one style", async ({ page }) => {
        await openTerminal(page, "phone", { fake });
        await page.addStyleTag({ content: SHOW });
        await wear(page, kind, "github");
        const watch = page.locator(".kb-term-phone__watch");
        await expect(watch).toHaveAttribute("data-kb-term-look", kind);
        await settle(page);
        // The phone's glyph edges move by a pixel between two runs (HIDE_CURSOR says so): the wider tolerance.
        await expect(watch).toHaveScreenshot(`phone-sheet-${kind}.png`, { maxDiffPixelRatio: 0.03 });
      });
    });
  });
}

/** The reconnect caption changes with every attempt: a fixed-width, invisible detail line, and an invisible header caption (the last text of its row). */
const FIXED_CAPTION = `.kb-term__caption { visibility: hidden !important; } .kb-term-state-overlay__detail { color: transparent !important; display: block; width: 24ch; height: 1.2em; overflow: hidden; white-space: nowrap; }`;

type Box = { x: number; y: number; width: number; height: number };

async function box(page: Page, selector: string): Promise<Box> {
  const b = await page.locator(selector).first().boundingBox();
  expect(b, `${selector} has a box`).not.toBeNull();
  return b!;
}

function overlap(a: Box, b: Box): boolean {
  return a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;
}

/** Blocked terminal with the needs-you banner showing: the widest state of the page. */
async function openBlocked(page: Page, rail: "open" | "mini" | "closed"): Promise<void> {
  await openTerminal(page, "desktop", { blocked: true, rail });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.locator(id("needs-you"))).toBeVisible({ timeout: 25_000 });
}

// VISFIX geometry: the goldens pin the pixels, these pin the defects they showed.
for (const vp of [
  { w: 1280, h: 720 },
  { w: 1440, h: 900 },
]) {
  test.describe(`BSNAP VISFIX layout (desktop ${vp.w}x${vp.h})`, () => {
    test.use({ viewport: { width: vp.w, height: vp.h }, reducedMotion: "reduce" });

    // D1: the small column of terminals owns a gutter; nothing sits under it.
    test("the small Terminals column overlaps neither the pane title nor the title bar's buttons", async ({ page }) => {
      await openBlocked(page, "open");
      await expect(page.locator(id("hub-frame"))).toHaveAttribute("data-level", "1");
      await expect(page.locator(id("switch-row"))).toHaveCount(1);
      const toggle = await box(page, id("hub-switch-toggle"));
      const side = await box(page, ".kb-hubframe__side");
      const mark = await box(page, id("switch-row"));
      expect(Math.abs(side.width - 84), `side column width ${side.width}`).toBeLessThanOrEqual(1);
      const buttons = page.locator(`${id("kb-term-bar")} button`);
      const count = await buttons.count();
      expect(count, "the title bar has its icon verbs").toBeGreaterThan(3);
      for (let i = 0; i < count; i += 1) {
        const bb = await buttons.nth(i).boundingBox();
        if (bb) expect(overlap(side, bb), `column ${JSON.stringify(side)} vs title bar button ${i} ${JSON.stringify(bb)}`).toBe(false);
      }
      // The bar's lead: the automatic name when the terminal has one (it then precedes the harness), else the harness.
      const leads = ["kb-term-harness"];
      if ((await page.locator(id("kb-term-name")).count()) > 0) leads.push("kb-term-name");
      for (const lead of leads) {
        const lb = await box(page, id(lead));
        expect(overlap(side, lb), `column ${JSON.stringify(side)} vs ${lead} ${JSON.stringify(lb)}`).toBe(false);
      }
      // The handle and the mark are inside the column, the handle above the mark; the column sits left of
      // the shell, not over it.
      for (const [what, b] of [["handle", toggle], ["mark", mark]] as const) {
        expect(b.x, `${what} left inside the column`).toBeGreaterThanOrEqual(side.x - 0.5);
        expect(b.x + b.width, `${what} right inside the column`).toBeLessThanOrEqual(side.x + side.width + 0.5);
      }
      expect(toggle.y + toggle.height, "the handle is above the first mark").toBeLessThanOrEqual(mark.y + 0.5);
      const shell = await box(page, id("term-shell"));
      expect(side.x + side.width).toBeLessThanOrEqual(shell.x + 0.5);
    });
  });
}

test.describe("BSNAP VISFIX layout (desktop 1280x720, banner shown)", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  // D2: no horizontal overflow, with the rail open, shrunk to its strip and closed.
  for (const rail of ["open", "mini", "closed"] as const) {
    test(`no horizontal overflow with the rail ${rail}; banner and its button are inside the window`, async ({ page }) => {
      await openBlocked(page, rail);
      const m = await page.evaluate(() => {
        const view = document.querySelector<HTMLElement>("main#main .view");
        const spine = document.querySelector<HTMLElement>(".kb-spine");
        return {
          inner: window.innerWidth,
          doc: document.documentElement.scrollWidth,
          view: view ? { sw: view.scrollWidth, cw: view.clientWidth } : null,
          spine: spine ? { sw: spine.scrollWidth, cw: spine.clientWidth, right: spine.getBoundingClientRect().right } : null,
          offenders: Array.from(document.querySelectorAll<HTMLElement>("body *"))
            .filter((el) => el.getBoundingClientRect().right > window.innerWidth + 0.5 && getComputedStyle(el).position !== "fixed")
            .slice(0, 6)
            .map((el) => `${el.tagName.toLowerCase()}.${String(el.className).slice(0, 40)}`),
        };
      });
      const why = JSON.stringify(m);
      expect(m.doc, `document scrollWidth ${why}`).toBeLessThanOrEqual(m.inner);
      expect(m.view?.sw, `view scrollWidth ${why}`).toBeLessThanOrEqual(m.view?.cw ?? 0);
      expect(m.spine?.right, `spine fits ${why}`).toBeLessThanOrEqual(m.inner + 0.5);
      const banner = await box(page, id("needs-you"));
      const jump = await box(page, id("needs-you-go"));
      expect(banner.x + banner.width, "banner right border inside").toBeLessThanOrEqual(m.inner + 0.5);
      expect(jump.x + jump.width, "Go to the question inside").toBeLessThanOrEqual(m.inner + 0.5);
      if (rail === "open") {
        const r = await box(page, ".kb-termshell__rail");
        expect(r.x + r.width, "rail right edge inside").toBeLessThanOrEqual(m.inner + 0.5);
      }
      if (rail === "mini") {
        const r = await box(page, id("term-rail-mini"));
        expect(r.x + r.width, "mini strip right edge inside").toBeLessThanOrEqual(m.inner + 0.5);
        // The needs-you state is the strip's jump to the request.
        await expect(page.locator(`button${id("mini-state")}`)).toHaveAttribute("data-run", "needs");
      }
    });
  }

  // D2: all six tabs are reachable inside the rail's box; the selected one is scrolled into view.
  test("each of the six rail tabs is fully inside the rail once selected", async ({ page }) => {
    await openBlocked(page, "open");
    for (const tab of [...TABS, "agents"]) {
      await page.locator(id(`term-tab-${tab}`)).click();
      await expect(page.locator(id(`term-tab-${tab}`))).toHaveAttribute("aria-selected", "true");
      await expect
        .poll(
          async () => {
            const r = await box(page, ".kb-termshell__rail");
            const t = await box(page, id(`term-tab-${tab}`));
            return t.x >= r.x - 0.5 && t.x + t.width <= r.x + r.width + 0.5;
          },
          { message: `tab ${tab} inside the rail`, timeout: 5_000 },
        )
        .toBe(true);
    }
  });

  // D3: the Spine search launcher stays one line next to the blocked chip.
  test("the Spine search box is one line beside the blocked chip", async ({ page }) => {
    await openBlocked(page, "open");
    await expect(page.locator(".kb-spine")).toBeVisible();
    const spine = await box(page, ".kb-spine");
    const search = await box(page, ".kb-spine .kb-search-mini");
    expect(search.height, "search box height").toBeLessThanOrEqual(44);
    expect(search.y).toBeGreaterThanOrEqual(spine.y - 0.5);
    expect(search.y + search.height).toBeLessThanOrEqual(spine.y + spine.height + 0.5);
    const lines = await page.locator(".kb-search-mini__placeholder").evaluate((el) => {
      const lh = parseFloat(getComputedStyle(el).lineHeight) || parseFloat(getComputedStyle(el).fontSize) * 1.5;
      return el.getBoundingClientRect().height / lh;
    });
    expect(lines, "placeholder lines").toBeLessThan(1.6);
  });
});

for (const vp of [
  { w: 360, h: 640 },
  { w: 390, h: 844 },
]) {
  test.describe(`BSNAP terminal page (phone ${vp.w}x${vp.h})`, () => {
    test.use({ viewport: { width: vp.w, height: vp.h }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });
    const tag = `phone-${vp.w}x${vp.h}`;

    // The pane text is hidden (see HIDE_CURSOR), so this pins the header row, the
    // sheet handle, the key bar and the Drive dock. The dock
    // renders without `drive: true` (that flag only fakes the POST routes), so
    // one shot covers both; a separate "drive" golden was a byte duplicate.
    test("shell, key bar and Drive dock", async ({ page }) => {
      await openTerminal(page, "phone");
      await expect(page.locator(id("term-sheet-handle"))).toHaveAttribute("aria-expanded", "false");
      await expect(page.locator(id("kb-drive"))).toBeVisible({ timeout: 15_000 });
      await expect(page.locator(id("kb-drive-keybar"))).toBeVisible();
      // VIS2 V5: no mask rectangle may cover the header row (title, switcher, close).
      const bar = await box(page, ".kb-term-phone__bar");
      for (const m of masks(page)) {
        for (let i = 0; i < (await m.count()); i += 1) {
          const mb = await m.nth(i).boundingBox();
          if (mb) expect(overlap(mb, bar), `a mask ${JSON.stringify(mb)} covers the header ${JSON.stringify(bar)}`).toBe(false);
        }
      }
      await shot(page, `${tag}-shell.png`);
    });

    // PHUI-TERM: the new surfaces. 390x844 only (the 360x640 chrome budget is pinned by the layout probe).
    if (vp.w === 390) {
      test("More sheet", async ({ page }) => {
        await openTerminal(page, "phone");
        await expect(page.locator(id("kb-drive"))).toBeVisible({ timeout: 15_000 });
        await openMore(page);
        await expect(page.locator(id("kb-term-more-fit"))).toBeVisible();
        // Offered once the session bound to the terminal is known.
        await expect(page.locator(id("kb-term-more-item-conversation-only"))).toBeVisible();
        await shot(page, `${tag}-more-sheet.png`);
      });

      // AGENTVIEW: the Agents tab in the panels sheet, and one agent over the whole screen.
      test("agents tab and an agent, large", async ({ page }) => {
        await mockAgents(page, agentsAnswer("workflow-open"));
        await openTerminal(page, "phone", { tab: "agents" });
        await page.locator(id("term-sheet-handle")).click();
        await expect(page.locator(id("agent-row"))).toHaveCount(6, { timeout: 20_000 });
        await shot(page, `${tag}-agents-list.png`);
        await page.locator('[data-testid="agent-row"][data-state="failed"] [data-testid="agent-open"]').click();
        await page.locator(id("agent-larger")).click();
        await expect(page.locator(`#kb-agent-sheet ${id("agent-trouble")}`)).toBeVisible();
        await shot(page, `${tag}-agent-large.png`);
      });

      /** The soft keyboard, modelled the way the layout probe does: the layout and visual viewport shrink, the screen keeps its size. */
      const keyboardUp = async (page: Page, height: number): Promise<void> => {
        const cdp = await page.context().newCDPSession(page);
        await cdp.send("Emulation.setDeviceMetricsOverride", { width: vp.w, height, deviceScaleFactor: 1, mobile: true, screenWidth: vp.w, screenHeight: vp.h });
        await expect.poll(() => page.evaluate(() => Math.round(window.visualViewport?.height ?? 0))).toBe(height);
      };

      test("keyboard open, typing directly", async ({ page }) => {
        await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "1"));
        await openTerminal(page, "phone");
        await expect(page.locator(id("kb-drive-keybar"))).toBeVisible({ timeout: 15_000 });
        const watch = (await page.locator(".kb-term-phone__watch").boundingBox())!;
        await page.touchscreen.tap(watch.x + 60, watch.y + 60);
        await expect(page.locator("[data-kb-term-input]")).toBeFocused();
        await keyboardUp(page, 480);
        await expect(page.locator(id("kb-drive-composer"))).toHaveCount(0);
        await shot(page, `${tag}-keyboard-direct.png`);
      });

      test("keyboard open, composer", async ({ page }) => {
        await openTerminal(page, "phone");
        await page.locator(id("kb-drive-input")).focus();
        await keyboardUp(page, 480);
        // Nothing is waiting on the operator: the quick replies give way to the keyboard.
        await expect(page.locator(id("kb-drive-replies"))).toHaveCount(0);
        await shot(page, `${tag}-keyboard-composer.png`);
      });
    }

    test("sheet open on the Conversation tab", async ({ page }) => {
      await openTerminal(page, "phone", { tab: "conversation" });
      await page.locator(id("term-sheet-handle")).click();
      await expect(page.locator(id("term-sheet-handle"))).toHaveAttribute("aria-expanded", "true");
      await expect(page.locator(id("term-tab-conversation"))).toHaveAttribute("aria-selected", "true");
      await shot(page, `${tag}-sheet-conversation.png`);
    });

    test("sheet open, Knowledge tab, a memory with its answers", async ({ page }) => {
      await openTerminal(page, "phone", { tab: "knowledge" });
      await page.locator(id("term-sheet-handle")).click();
      const row = await openMemory(page, "port");
      await act(row, "not").click();
      // The answers come up under the pointer: a finger does not rest there.
      await page.mouse.move(0, 0);
      // The time of the last turn is scrolled away: its mask would be drawn over the sheet.
      await shot(page, `${tag}-sheet-knowledge.png`, page.locator("dialog[open] time"));
    });

    if (tag === "phone-390x844") {
      test("sheet open, Knowledge tab, a memory with its answers, light", async ({ page }) => {
        await openTerminal(page, "phone", { theme: "light", tab: "knowledge" });
        await page.locator(id("term-sheet-handle")).click();
        const row = await openMemory(page, "port");
        await act(row, "not").click();
        await page.mouse.move(0, 0);
        await shot(page, `${tag}-sheet-knowledge-light.png`, page.locator("dialog[open] time"));
      });
    }

    test("sheet open on the Files tab", async ({ page }) => {
      await openTerminal(page, "phone", { tab: "files" });
      await page.locator(id("term-sheet-handle")).click();
      await expect(page.locator(id("foryou-row"))).toHaveCount(2, { timeout: 20_000 });
      await shot(page, `${tag}-sheet-files.png`);
    });

    if (tag === "phone-390x844") {
      for (const theme of ["dark", "light"] as const) {
        test(`sheet open on the Files tab: You sent, ${theme}`, async ({ page }) => {
          await openTerminal(page, "phone", { theme, tab: "files", fake: { fileDelete: true } });
          await page.locator(id("term-sheet-handle")).click();
          await page.locator("#files-list-sent").click();
          await expect(page.locator(id("sent-row"))).toHaveCount(1, { timeout: 20_000 });
          await shot(page, `${tag}-sheet-files-sent-${theme}.png`);
        });
      }
    }

    test("needs-you banner", async ({ page }) => {
      await openTerminal(page, "phone", { blocked: true });
      await page.evaluate(() => window.dispatchEvent(new Event("focus")));
      await expect(page.locator(id("needs-you"))).toBeVisible({ timeout: 25_000 });
      await shot(page, `${tag}-needs-banner.png`);
    });
  });
}

// NOW2: what the Now tab takes from the project's board, in both themes. The desktop picture is the whole tab, in a
// window high enough for it; the phone's are the sheet as it opens, and its notes.
for (const theme of ["dark", "light"] as const) {
  test.describe(`BSNAP the board in Now, ${theme}`, () => {
    test.describe("desktop", () => {
      test.use({ viewport: { width: 1280, height: 2200 }, reducedMotion: "reduce" });
      test("the whole tab", async ({ page }) => {
        await openTerminal(page, "desktop", { theme, tab: "now", busyBoard: true });
        await expect(page.locator(id("now-q"))).toHaveCount(2, { timeout: 20_000 });
        await expect(page.locator(id("now-note"))).toHaveCount(2);
        await expect(page.locator(id("now-queue-body"))).toBeVisible();
        // "may have ended" and the age are both on the page, not behind the dots.
        for (const line of await page.locator(id("now-q-line")).all()) {
          expect(await line.evaluate((el) => el.scrollHeight - el.clientHeight + el.scrollWidth - el.clientWidth), "a cut line").toBeLessThanOrEqual(1);
        }
        await settle(page);
        await expect(page.locator(id("now-rail"))).toHaveScreenshot(`desktop-now-board-${theme}.png`, { maxDiffPixelRatio: MAX_DIFF, mask: masks(page) });
      });
    });
    test.describe("phone", () => {
      test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });
      test("the questions, and the notes", async ({ page }) => {
        await openTerminal(page, "phone", { theme, tab: "now", busyBoard: true });
        await page.locator(id("term-sheet-handle")).click();
        await expect(page.locator(id("now-q"))).toHaveCount(2, { timeout: 20_000 });
        await expect(page.locator(id("now-note"))).toHaveCount(2);
        await expect(page.locator(id("now-queue-body"))).toBeAttached();
        await shot(page, `phone-390x844-now-board-${theme}.png`);
        await page.locator(id("now-notes")).evaluate((el) => el.scrollIntoView({ block: "end" }));
        await shot(page, `phone-390x844-now-notes-${theme}.png`);
      });
    });
  });
}
