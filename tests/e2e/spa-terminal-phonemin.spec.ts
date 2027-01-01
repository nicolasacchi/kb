import { test, expect, devices, type Locator, type Page, type Request } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { tapMoreRow } from "./fixtures/phone-more";
import { SETTLE, boxesOf, type Box } from "./fixtures/boxes";

// PHIN3: phone direct typing is on by default. This suite's subject is the composer / REST key
// path (and its pixel goldens), so it starts from the stored opt-out; a later init script that
// seeds the pref on (PHIN0 and friends) still wins because it runs after this one.
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "0"));
});

// PHONEMIN - the phone polish pass on the web terminal. CHROMIUM only, touch emulation, every read
// synthetic (the mocks below are copied from spa-terminal-visual.spec.ts, not imported, so that spec
// can keep changing on its own):
//   (a) the needs strip sits UNDER the header, collapsed by default, dismissable per ask;
//   (b) Find on the phone (Commands sheet entry, find bar above the dock);
//   (c) Fit to phone in landscape;
//   (d) a successful paste collapses the rail sheet, a refused one leaves it open;
//   (e) every control in the phone header and in each rail tab is at least 44 x 44;
//   (f) the Type-directly switch clears the sheet grip by 8 px.

const T0 = 1_760_000_000;
const VIEWER = "ws-e2eviewer01";
/** The live-status poll of the page (`POLL_MS` in web/src/hooks/useLiveSessions.ts). */
const LIVE_POLL_MS = 10_000;
const id = (t: string) => `[data-testid="${t}"]`;
const TABS = ["now", "conversation", "changes", "files", "knowledge"] as const;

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
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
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
  // Knowledge
  await json(page, new RegExp(`/api/sessions/${SID}/recalls`), {
    recalls: [
      { kb: "mem", id: "a", title: "ranked memory", source_relative: "m/a.html", used: false, pos: 2 },
      { kb: "mem", id: "b", title: "unranked memory", source_relative: "m/b.html", used: false },
    ],
  });
  await json(page, new RegExp(`/api/sessions/${SID}/memories`), { memories: [{ id: "w", kb: "mem", title: "written", path: "/x", source_relative: "m/w.html" }] });
  await json(page, new RegExp(`/api/sessions/${SID}/research`), { research: [{ kind: "web", query: "a query" }] });
  await json(page, /\/api\/memory\/recall/, {
    ms: 1,
    hits: [{ id: "h1", kb: "mem", title: "line one\nline two", source_relative: "m/h1.html", score: 1, salience: 1, pinned: false, path: "/p" }],
  });
  // Files
  await json(page, `**/api/terms/${TERM_ID}/ls?*`, {
    root: "cwd",
    dir: "/work/synthetic",
    entries: [{ name: "out.txt", kind: "file", bytes: 5, mtime_unix: T0 - 3600, hidden: false }],
    truncated: false,
    skipped: 0,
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

async function box(page: Page, selector: string): Promise<Box> {
  const b = await page.locator(selector).first().boundingBox();
  expect(b, `${selector} has a box`).not.toBeNull();
  return b!;
}

function overlap(a: Box, b: Box): boolean {
  return a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;
}

type Stats = Awaited<ReturnType<typeof installFakeTerminal>> & {
  drive: Array<{ op: string; json: Record<string, unknown> | null }>;
  inputs: string[];
  replyDrive: (op: string, status: number, body?: unknown) => void;
};

// The ask the live-status mock reports; a test changes it to make a NEW ask.
const ask = { blocked: false, since: T0 - 90 };

async function mockLiveAsk(page: Page): Promise<void> {
  await page.route("**/api/sessions/live-status", (r) =>
    r.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        sessions: [
          {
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
            blocked: ask.blocked,
            ...(ask.blocked ? { blocked_tool: "Bash", blocked_since_unix: ask.since, detail_reason: "Synthetic permission needed" } : {}),
            last_tool: "Edit",
            last_tool_at: T0 - 20,
            status: { model: "claude-opus-4-8", context_pct: 41 },
          },
        ],
      }),
    }),
  );
}

/**
 * The requests in flight of each page `openPhone` opened, and how many it has started. The SharedWorker's script is
 * left out: Chromium announces it on the page but reports its end only to the worker, which Playwright does not follow.
 */
const nets = new WeakMap<Page, { pending: Set<Request>; started: number }>();

function trackRequests(page: Page): void {
  const net = { pending: new Set<Request>(), started: 0 };
  const done = (r: Request): void => void net.pending.delete(r);
  page.on("request", (r) => {
    if (/\/sse\.worker[-.][^/]*$/.test(new URL(r.url()).pathname)) return;
    net.pending.add(r);
    net.started += 1;
  });
  page.on("requestfinished", done);
  page.on("requestfailed", done);
  nets.set(page, net);
}

/**
 * Let `ms` pass for the page: wait for its requests (never longer than `ms`), run every page timer due in the rest
 * of that time, then wait for what those timers requested. The answers are drawn when this returns.
 */
async function elapse(page: Page, ms: number): Promise<void> {
  const net = nets.get(page)!;
  const deadline = Date.now() + ms;
  const quiet = async (): Promise<void> => {
    let seen: number;
    do {
      seen = net.started;
      while (net.pending.size > 0 && Date.now() < deadline) await new Promise((r) => setTimeout(r, 10));
      // Two rendered frames: the page clock owns requestAnimationFrame, a ResizeObserver still follows the frames.
      await page.evaluate(async () => {
        for (let i = 0; i < 2; i++) {
          await new Promise<void>((done) => {
            const ro = new ResizeObserver(() => {
              ro.disconnect();
              done();
            });
            ro.observe(document.documentElement);
          });
        }
      });
    } while ((net.pending.size > 0 || net.started !== seen) && Date.now() < deadline);
  };
  await quiet();
  const left = deadline - Date.now();
  if (left > 0) await page.clock.runFor(left);
  await quiet();
}

async function openPhone(page: Page, o: { blocked?: boolean; tab?: string; refuse?: boolean; sent?: unknown[] } = {}): Promise<Stats> {
  trackRequests(page);
  ask.blocked = o.blocked ?? false;
  ask.since = T0 - 90;
  await page.clock.setFixedTime(T0 * 1000);
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true, viewer: VIEWER })) as unknown as Stats;
  await mockAll(page, { blocked: ask.blocked });
  if (o.sent) await json(page, new RegExp(`/api/terms/${TERM_ID}/ls\\?.*root=up`), { root: "up", dir: "/run/synthetic/up", entries: o.sent, truncated: false, skipped: 0 });
  // Registered last, so it wins: the same read, but the test can change the ask.
  await mockLiveAsk(page);
  await page.addInitScript((tab) => {
    localStorage.setItem("kb:prefs", JSON.stringify({ theme: "dark" }));
    if (tab) localStorage.setItem("kb-term-rail-tab", tab);
  }, o.tab ?? "");
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(page.locator(id("term-shell"))).toHaveAttribute("data-kb-term-layout", "phone", { timeout: 20_000 });
  await expect(page.locator("[data-kb-term-viewport]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(id("kb-drive"))).toBeVisible({ timeout: 15_000 });
  return stats;
}

/** The page's next live-status read, now: no focus or visibility event triggers it, only the poll timer does. */
async function pollLive(page: Page): Promise<void> {
  // A jump that lands while a read is settling requests nothing; the next poll then comes a full interval later.
  const read = page.waitForResponse((r) => r.url().endsWith("/api/sessions/live-status"), { timeout: 20_000 });
  await page.clock.fastForward(LIVE_POLL_MS);
  await (await read).finished();
}

const typed = (s: Stats): string =>
  s.inputs
    .map((f) => JSON.parse(f) as { t: string; data?: string })
    .filter((m) => m.t === "input")
    .map((m) => m.data ?? "")
    .join("");

// (a) The needs strip never covers the header.
for (const vp of [
  { w: 360, h: 640 },
  { w: 390, h: 844 },
]) {
  test.describe(`PHONEMIN needs strip ${vp.w}x${vp.h}`, () => {
    test.use({ viewport: { width: vp.w, height: vp.h }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

    test("collapsed under the header; Close and More stay clickable; Show expands inside the screen; Dismiss is per ask", async ({ page }) => {
      await openPhone(page, { blocked: true });
      const strip = page.locator(id("needs-you"));
      await expect(strip).toBeVisible({ timeout: 25_000 });
      await expect(page.locator(id("needs-you-toggle"))).toHaveText("Show");
      await expect(strip.locator(id("perm-card"))).toHaveCount(0);

      // The strip and the header rows share no pixel, and the strip starts below them.
      const parts = { strip: id("needs-you"), bar: ".kb-term-phone__bar", watch: ".kb-term-phone__watch" };
      await expect(async () => {
        const header: Record<string, string> = { bar: parts.bar };
        if ((await page.locator(".kb-term-phone__extra").count()) > 0) header["extra row"] = ".kb-term-phone__extra";
        const { strip: s, ...rows } = await boxesOf(page, { strip: parts.strip, ...header }, { first: true });
        expect(s.y, "strip starts below a header that has its height").toBeGreaterThan(40);
        for (const [what, row] of Object.entries(rows)) {
          expect(overlap(s, row), `strip ${JSON.stringify(s)} covers the header ${what} ${JSON.stringify(row)}`).toBe(false);
          expect(s.y, `strip starts at or below the header ${what}`).toBeGreaterThanOrEqual(row.y + row.height - 0.5);
        }
      }).toPass(SETTLE);

      // Close (Hide panel) and More are reachable (a trial click checks the hit target) while it is shown.
      // PHUI-TERM: End is a row of the More sheet now, not a title-bar button.
      await page.locator(id("kb-term-close")).click({ trial: true });
      await page.locator(id("kb-term-phone-more")).click({ trial: true });

      // 44 px targets on the strip's own controls.
      for (const t of ["needs-you-toggle", "needs-you-dismiss"]) {
        const c = await box(page, id(t));
        expect(c.width, `${t} width`).toBeGreaterThanOrEqual(43.5);
        expect(c.height, `${t} height`).toBeGreaterThanOrEqual(43.5);
      }

      // The strip is an overlay: the Watch pane keeps its size, and the strip itself stays one slim row.
      const { strip: b, bar, watch } = await boxesOf(page, parts, { first: true });
      // (PHUI-TERM: the header is one 45 px bar, so the pane is far taller than the 142 px the old three rows left.)
      expect(watch.height, `watch ${JSON.stringify(watch)}`).toBeGreaterThanOrEqual(130);
      expect(b.height, "collapsed strip is one slim row").toBeLessThanOrEqual(64);
      const uncovered = watch.y + watch.height - Math.max(watch.y, b.y + b.height);
      expect(uncovered, `uncovered watch ${uncovered}`).toBeGreaterThanOrEqual(110);

      // Show: the full card, scrolling inside the screen, header still reachable.
      await page.locator(id("needs-you-toggle")).click();
      await expect(strip.locator(id("perm-says"))).toBeVisible();
      await expect(page.locator(id("needs-you-toggle"))).toHaveText("Hide");
      const open = await box(page, id("needs-you"));
      expect(open.y + open.height, "expanded card ends inside the viewport").toBeLessThanOrEqual(vp.h + 0.5);
      expect(overlap(open, bar), "expanded card covers the header").toBe(false);
      await page.locator(id("kb-term-close")).click({ trial: true });
      await page.locator(id("needs-you-toggle")).click();

      // Dismiss hides it for THIS ask; a new ask (a later block start) shows it again, collapsed.
      await page.locator(id("needs-you-dismiss")).click();
      await expect(strip).toHaveCount(0);
      const after = await box(page, ".kb-term-phone__watch");
      expect(after.height, "the strip never resized the Watch pane").toBeCloseTo(watch.height, 0);
      // The same ask is read again: the strip stays away while the page takes the answer in.
      await pollLive(page);
      await page.waitForTimeout(500);
      await expect(strip).toHaveCount(0);
      ask.since = T0 - 30;
      await pollLive(page);
      await expect(strip).toBeVisible({ timeout: 25_000 });
      await expect(page.locator(id("needs-you-toggle"))).toHaveText("Show");
    });
  });
}

// (b) Find on the phone.
test.describe("PHONEMIN find on the phone", () => {
  test.use({ viewport: { width: 360, height: 640 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

  test("opens from the Commands sheet above the dock, steps through matches, closes on Escape, sends nothing", async ({ page }) => {
    const stats = await openPhone(page);
    const dockBefore = await box(page, id("kb-drive"));
    // PHUI-TERM: the Commands sheet opens from the More sheet (or a held /), no Cmds key.
    await tapMoreRow(page, "commands");
    await page.locator(id("kb-term-phone-find")).click();
    const bar = page.locator(id("kb-term-phone-findbar"));
    await expect(bar).toBeVisible();
    await expect(page.locator(id("kb-drive-cmdsheet"))).toHaveCount(0);
    await expect(page.locator(id("kb-term-phone-find-input"))).toBeFocused();
    await expect(async () => {
      const { find, dock } = await boxesOf(page, { find: id("kb-term-phone-findbar"), dock: id("kb-drive") }, { first: true });
      expect(find.y + find.height, "bar is above the dock").toBeLessThanOrEqual(dock.y + 0.5);
      expect(dock.height, "the dock is not resized by Find").toBeCloseTo(dockBefore.height, 0);
    }).toPass(SETTLE);
    for (const t of ["kb-term-phone-find-prev", "kb-term-phone-find-next", "kb-term-phone-find-close"]) {
      const c = await box(page, id(t));
      expect(c.width, `${t} width`).toBeGreaterThanOrEqual(43.5);
      expect(c.height, `${t} height`).toBeGreaterThanOrEqual(43.5);
    }
    await page.locator(id("kb-term-phone-find-input")).fill("L00001");
    await expect(page.locator(id("kb-term-phone-find-note"))).toContainText("matches");
    await page.locator(id("kb-term-phone-find-next")).click();
    await expect(page.locator(id("kb-term-phone-find-note"))).toHaveText(/^1\/\d+$/);
    await page.locator(id("kb-term-phone-find-next")).click();
    await expect(page.locator(id("kb-term-phone-find-note"))).toHaveText(/^2\/\d+$/);
    await page.locator(id("kb-term-phone-find-input")).press("Escape");
    await expect(bar).toHaveCount(0);
    expect(typed(stats), "Find never writes to the socket").toBe("");
  });
});

// (c) Fit to phone in landscape.
// A real phone profile: the phone panel's predicate wants a coarse pointer and a short device side.
const { defaultBrowserType: _browser, ...PIXEL7 } = devices["Pixel 7"];
void _browser;
test.describe("PHONEMIN landscape Fit", () => {
  test.use({ ...PIXEL7, viewport: { width: 915, height: 412 }, screen: { width: 915, height: 412 }, reducedMotion: "reduce" });

  test("the landscape Fit control is reachable, 44 px, inside the screen, and takes the grid once", async ({ page }) => {
    const stats = await openPhone(page);
    const fit = page.locator(id("kb-drive-fit-land"));
    await expect(fit).toBeVisible();
    await expect(page.locator(id("kb-drive-fit"))).toHaveCount(0);
    const f = await box(page, id("kb-drive-fit-land"));
    expect(f.width).toBeGreaterThanOrEqual(43.5);
    expect(f.height).toBeGreaterThanOrEqual(43.5);
    expect(f.x).toBeGreaterThanOrEqual(0);
    expect(f.y).toBeGreaterThanOrEqual(0);
    expect(f.x + f.width).toBeLessThanOrEqual(915.5);
    expect(f.y + f.height).toBeLessThanOrEqual(412.5);
    const sheet = await box(page, "[data-kb-sheet]");
    const watch = await box(page, ".kb-term-phone__watch");
    expect(watch.height / sheet.height, "the Watch pane keeps half the sheet").toBeGreaterThanOrEqual(0.5);
    await fit.click();
    await expect.poll(() => stats.drive.map((c) => c.op)).toEqual(["take-size"]);
  });
});

// (d) The sheet collapses after a successful paste only.
test.describe("PHONEMIN paste collapses the sheet", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

  const openSheet = async (page: Page, tab: string): Promise<void> => {
    await page.locator(id("term-sheet-handle")).click();
    await expect(page.locator(id("term-sheet"))).toHaveAttribute("data-open", "1");
    await page.locator(id(`term-tab-${tab}`)).click();
    await expect(page.locator(id(`term-tab-${tab}`))).toHaveAttribute("aria-selected", "true");
  };

  /** One file he sent, and the button of its row that puts it on the prompt. */
  const openSent = async (page: Page): Promise<{ stats: Stats; paste: Locator }> => {
    const stats = await openPhone(page, { tab: "files", sent: [{ name: "0123456789ab-notes.txt", kind: "file", bytes: 5, mtime_unix: T0 - 3600, hidden: false }] });
    await openSheet(page, "files");
    await page.locator("#files-list-sent").click();
    return { stats, paste: page.locator(id("sent-row")).getByRole("button", { name: "Put notes.txt on the prompt" }) };
  };

  test("Files: pasting a path drops the sheet to its grip", async ({ page }) => {
    const { stats, paste } = await openSent(page);
    await expect(paste).toBeVisible({ timeout: 15_000 });
    await paste.click();
    await expect.poll(() => stats.drive.map((c) => c.op)).toContain("paste");
    await expect(page.locator(id("term-sheet"))).toHaveAttribute("data-open", "0");
  });

  test("Files: a refused paste leaves the sheet open", async ({ page }) => {
    const { stats, paste } = await openSent(page);
    stats.replyDrive("paste", 409, { type: "urn:kb:errors:terminal-conflict", title: "Conflict", status: 409, detail: "synthetic refusal" });
    await paste.click();
    await expect.poll(() => stats.drive.map((c) => c.op)).toContain("paste");
    // The toast is raised where a success would have closed the sheet, so after it nothing is left to close it.
    await expect(page.locator('[data-kb-toast="err"]')).toContainText("synthetic refusal");
    await elapse(page, 800);
    await expect(page.locator(id("term-sheet"))).toHaveAttribute("data-open", "1");
  });

  test("Conversation: pasting an excerpt drops the sheet to its grip", async ({ page }) => {
    const stats = await openPhone(page, { tab: "conversation" });
    await openSheet(page, "conversation");
    // PHUICONV: Paste excerpt sits behind the row's More button on the phone.
    // The newest turn stands first and still asks, so it has no answer: the oldest one has.
    await page.locator(id("conv-more")).last().click({ timeout: 15_000 });
    const paste = page.locator(id("conv-paste-excerpt")).first();
    await expect(paste).toBeVisible({ timeout: 15_000 });
    await paste.click();
    await expect.poll(() => stats.drive.map((c) => c.op)).toContain("paste");
    await expect(page.locator(id("term-sheet"))).toHaveAttribute("data-open", "0");
  });
});

// (e) Touch targets: every visible control in the header and in each rail tab.
test.describe("PHONEMIN 44 px touch targets (360x640)", () => {
  test.use({ viewport: { width: 360, height: 640 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

  // Inline text links inside running prose may stay smaller. None are known today: the list is empty on
  // purpose, and an entry needs a selector plus the reason it is prose.
  const PROSE_LINKS: Array<{ selector: string; reason: string }> = [];

  const undersized = (page: Page, scope: string) =>
    page.evaluate(
      ([root, prose]) => {
        const out: string[] = [];
        document.querySelectorAll<HTMLElement>(root).forEach((scopeEl) => {
          scopeEl
            .querySelectorAll<HTMLElement>('button, a[href], summary, [role="button"], [role="tab"], [role="menuitem"]')
            .forEach((el) => {
              if (prose.some((p: string) => el.matches(p))) return;
              const cs = getComputedStyle(el);
              if (cs.visibility === "hidden" || cs.display === "none") return;
              const r = el.getBoundingClientRect();
              // A visually-hidden control (screen-reader-only) is not a touch target.
              if (r.width <= 1 && r.height <= 1) return;
              if (r.width < 43.5 || r.height < 43.5) {
                const name = el.getAttribute("data-testid") ?? el.getAttribute("data-act") ?? el.className;
                out.push(`${el.tagName.toLowerCase()}[${String(name).slice(0, 60)}] ${Math.round(r.width)}x${Math.round(r.height)} "${(el.textContent ?? "").trim().slice(0, 24)}"`);
              }
            });
        });
        return out;
      },
      [scope, PROSE_LINKS.map((p) => p.selector)] as [string, string[]],
    );

  test("the phone header, the terminal switcher rows and the sheet handle row", async ({ page }) => {
    await openPhone(page);
    expect(await undersized(page, ".kb-term-phone__bar, .kb-term-phone__extra")).toEqual([]);
    await page.locator(id("kb-term-switcher") + " button").first().click();
    await expect(page.locator(id("kb-term-switcher-pop"))).toBeVisible();
    expect(await undersized(page, id("kb-term-switcher-pop"))).toEqual([]);
  });

  for (const tab of TABS) {
    test(`rail sheet, ${tab} tab`, async ({ page }) => {
      await openPhone(page, { tab });
      await page.locator(id("term-sheet-handle")).click();
      await expect(page.locator(id(`term-tab-${tab}`))).toHaveAttribute("aria-selected", "true");
      await elapse(page, 800);
      expect(await undersized(page, ".kb-termshell__sheet-body")).toEqual([]);
    });
  }
});

// The handle row and the tabs of the open sheet keep their place: only the tab's body scrolls. Below 480 px the strip
// has no room for the open tab's name, so the handle row says it.
for (const vp of [
  { w: 360, h: 640 },
  { w: 390, h: 844 },
  { w: 430, h: 932 },
  { w: 480, h: 932 },
]) {
  test.describe(`PHONEMIN open sheet ${vp.w}x${vp.h}`, () => {
    test.use({ viewport: { width: vp.w, height: vp.h }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

    test("scrolled to its end, the handle and the tabs are where they were, and one place names the open tab", async ({ page }) => {
      // Many files were sent, so the tab is longer than the sheet.
      const sent = Array.from({ length: 20 }, (_, i) => ({ name: `${String(i).padStart(12, "0")}-file-${i}.txt`, kind: "file", bytes: 5, mtime_unix: T0 - 3600 - i, hidden: false }));
      await page.addInitScript((t) => localStorage.setItem("kb-term-rail-lists", JSON.stringify({ since: 0, seen: {}, open: { [`files ${t}`]: "sent" } })), TERM_ID);
      await openPhone(page, { tab: "files", sent });
      await page.locator(id("term-sheet-handle")).click();
      // The tab itself; a tab with a switch has a list of its own inside.
      const panel = page.locator(`${id("term-sheet")} [role="tabpanel"]`).first();
      await expect(page.locator(id("sent-row"))).toHaveCount(8, { timeout: 15_000 });
      const parts = { sheet: id("term-sheet"), handle: id("term-sheet-handle"), tabs: `${id("term-sheet")} [role="tablist"]` };
      await expect(async () => {
        await panel.evaluate((el) => el.scrollTo(0, 0));
        const before = await boxesOf(page, parts, { first: true });
        expect(await panel.evaluate((el) => (el.scrollTo(0, el.scrollHeight), el.scrollTop)), "the body scrolls").toBeGreaterThan(0);
        const after = await boxesOf(page, parts, { first: true });
        expect(after).toEqual(before);
        expect(after.tabs.y).toBeGreaterThanOrEqual(after.sheet.y);
        expect(after.tabs.y + after.tabs.height).toBeLessThanOrEqual(vp.h);
      }).toPass(SETTLE);
      expect(await page.locator(".kb-termshell__sheet-body").evaluate((el) => (el.scrollTo(0, el.scrollHeight), el.scrollTop)), "nothing else in the sheet does").toBe(0);

      const inRow = page.locator(".kb-panel__handle-name");
      const inStrip = page.locator(`${id("term-tab-files")} .kb-panel__tab-label`);
      await expect(inRow).toHaveText("Files");
      await expect(inRow).toBeVisible({ visible: vp.w < 480 });
      expect((await inStrip.boundingBox())!.width > 1, "the strip has the name").toBe(vp.w >= 480);
      await expect(page.locator(id("term-tab-files"))).toHaveAccessibleName("Files");
    });
  });
}

// (f) The rail sheet's grip (a fixed handle on the right edge, at mid-height) never covers a title-bar or dock control.
for (const vp of [
  { w: 360, h: 640 },
  { w: 390, h: 844 },
]) {
  test.describe(`PHONEMIN grip clearance ${vp.w}x${vp.h}`, () => {
    test.use({ viewport: { width: vp.w, height: vp.h }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

    test("the grip shares no pixel with the title bar, the key bar or the composer; the pinned keys stay", async ({ page }) => {
      await openPhone(page);
      await expect(page.locator(id("term-sheet-handle"))).toHaveAttribute("aria-expanded", "false");
      await expect(page.locator(id("kb-drive-direct-toggle"))).toBeVisible();
      await expect(page.locator(id("kb-drive-key-Enter"))).toBeVisible();
      await expect(async () => {
        const parts = {
          grip: id("term-sheet-handle"),
          "title bar": ".kb-term-phone__bar",
          "key bar": id("kb-drive-keybar"),
          "Enter key": id("kb-drive-key-Enter"),
        };
        const { grip, ...others } = await boxesOf(page, parts, { first: true });
        for (const [what, b] of Object.entries(others)) {
          expect(overlap(grip, b), `grip ${JSON.stringify(grip)} covers the ${what} ${JSON.stringify(b)}`).toBe(false);
        }
      }).toPass(SETTLE);
    });
  });
}
