import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// BSNAP (hub half) -- visual baselines for the /terminals hub list and the
// launch sheet, on desktop and two phone sizes. Same rules as
// spa-terminal-visual.spec.ts: goldens are generated ONLY on CI
// (workflow_dispatch update_snapshots=true), the term list and sessions reads
// are synthetic, and the clock is fixed. Taken on top of HUBACT (row actions).
// TERMUI: the list is the tally plus one group per project (three here: the
// blocked one first, the one with only an ended terminal last, its Completed
// group open). The goldens pin that page (the launch shots show it behind the
// dialog), so a change to the grouping moves all six.

const MAX_DIFF = 0.01;
const T0 = 1_760_000_000;
const id = (t: string) => `[data-testid="${t}"]`;

const HIDE = `
  *, *::before, *::after { caret-color: transparent !important; animation: none !important; transition: none !important; }
  .pill-container { display: none !important; }
`;

function row(tid: string, o: Record<string, unknown> = {}) {
  return {
    id: tid,
    harness: "omp",
    cwd: "/synthetic",
    started_unix: T0 - 3600,
    resume_sid: null,
    pane_pid: 1,
    cols: 120,
    rows: 40,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: null,
    conf_version: 1,
    anchor_pid: null,
    stale: false,
    session_id: null,
    state: "working",
    blocked: false,
    ...o,
  };
}

async function openHub(page: Page): Promise<void> {
  await page.clock.setFixedTime(T0 * 1000);
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        terms: [
          row(TERM_ID),
          row("t-vis-blocked", { harness: "claude", cwd: "/synthetic/project-alpha", blocked: true }),
          row("t-vis-ended", { harness: "codex", cwd: "/synthetic/project-beta", pane_dead: true, exit_code: 0 }),
        ],
      }),
    });
  });
  await page.route(/\/api\/sessions\?/, (route) =>
    route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ sessions: [], next_cursor: null }) }),
  );
  // The launcher opens at these: active now, so the row says "today" on every run.
  const now = Math.floor(Date.now() / 1000);
  const project = (name: string, harness: string) => ({
    id: `p-${name}`, name, cwd: `/synthetic/${name}`, harness, starts_30d: 3, last_start_unix: now, active_unix: now,
    last: { session_id: `s-${name}`, name: `Work on ${name}`, harness, cwd: `/synthetic/${name}`, active_unix: now, running: false },
  });
  await page.route("**/api/term-starts", (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        projects: [project("garden", "omp"), project("kitchen", "claude"), project("porch", "omp")],
        models: { omp: "luna-6", claude: "opus-9" },
        last_harness: "omp",
      }),
    }),
  );
  await page.addInitScript(() => localStorage.setItem("kb:prefs", JSON.stringify({ theme: "dark" })));
  await page.goto(`${BASE}/terminals`);
  await expect(page.locator(id("hub-row"))).toHaveCount(3, { timeout: 20_000 });
  await page.addStyleTag({ content: HIDE });
}

async function shot(page: Page, name: string): Promise<void> {
  await page.evaluate(() => document.fonts.ready);
  await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
  await page.waitForTimeout(500);
  await page.evaluate(() => window.scrollTo(0, 0));
  await expect(page).toHaveScreenshot(name, {
    maxDiffPixelRatio: MAX_DIFF,
    mask: [page.locator(".kb-statusind"), page.locator("time")],
  });
}

for (const vp of [
  { tag: "desktop-1280x720", w: 1280, h: 720, phone: false },
  { tag: "phone-360x640", w: 360, h: 640, phone: true },
  { tag: "phone-390x844", w: 390, h: 844, phone: true },
]) {
  test.describe(`BSNAP hub (${vp.tag})`, () => {
    test.use({
      viewport: { width: vp.w, height: vp.h },
      reducedMotion: "reduce",
      ...(vp.phone ? { hasTouch: true, isMobile: true } : {}),
    });

    test("hub list", async ({ page }) => {
      await openHub(page);
      await expect(page.locator(id("hub-row")).first()).toHaveAttribute("data-tier", "needs");
      await expect(page.locator(id("hub-group"))).toHaveCount(3);
      await expect(page.locator(id("hub-group")).first()).toHaveAttribute("data-project", "project-alpha");
      await expect(page.locator(id("hub-tally"))).toBeVisible();
      // The ended terminal is drawn (its project has nothing running), so the golden shows a completed row too.
      await expect(page.locator(`${id("hub-group-ended")} ${id("hub-row")}`)).toBeVisible();
      await shot(page, `hub-${vp.tag}-list.png`);
    });

    test("launch sheet", async ({ page }) => {
      await openHub(page);
      await page.locator(id("hub-new")).click();
      await expect(page.locator(id("launch-start-row"))).toHaveCount(3);
      await shot(page, `hub-${vp.tag}-launch.png`);
    });
  });
}
