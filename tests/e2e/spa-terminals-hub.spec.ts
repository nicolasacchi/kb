import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// HUBDOOR — the Terminals door (sixth Spine door, admitted callers only), the
// /terminals hub list and the /term/:id redirect. Transport is the fake tap;
// the fixture's identity is terminal-admitted, and the term list is re-routed
// here to carry a second, blocked terminal. CHROMIUM desktop only.

const OTHER_ID = "t-e2e-2";

function row(id: string, o: Record<string, unknown> = {}) {
  return {
    id,
    harness: "omp",
    cwd: "/synthetic",
    started_unix: 1760000000,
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

async function twoTerms(page: Page, blockedId: string | null): Promise<void> {
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.continue();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        terms: [row(TERM_ID, { blocked: blockedId === TERM_ID }), row(OTHER_ID, { blocked: blockedId === OTHER_ID })],
      }),
    });
  });
}

async function notAdmitted(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: false } });
  });
}

const DOOR = '[data-testid="header-terminals-tab"]';

test.describe("HUBDOOR Terminals door and hub", () => {
  test("door with a pill for the one blocked terminal; the hub lists it first and rows open /terminals/<id>", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await twoTerms(page, OTHER_ID);
    await page.goto(`${BASE}/`);
    const door = page.locator(DOOR);
    await expect(door).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('[data-testid="door-badge-terminals"]')).toHaveText("1");
    await expect(page.getByRole("link", { name: /Terminals\s*,\s*1 needs attention/ })).toBeVisible();
    await door.click();
    await expect(page).toHaveURL(/\/terminals$/);
    const rows = page.locator('[data-testid="hub-row"]');
    await expect(rows).toHaveCount(2, { timeout: 15_000 });
    await expect(rows.first()).toHaveAttribute("data-term", OTHER_ID);
    await expect(rows.first()).toHaveAttribute("data-tier", "needs");
    await rows.nth(1).click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  });

  test("/term/<id> lands on /terminals/<id> with the viewport live", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  });

  test("a caller without the terminal tier sees no door and a refused card on /terminals", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await notAdmitted(page);
    await page.goto(`${BASE}/`);
    await expect(page.locator('[data-testid="header-search-tab"]')).toBeVisible({ timeout: 20_000 });
    await expect(page.locator(DOOR)).toHaveCount(0);
    await page.goto(`${BASE}/terminals`);
    await expect(page.getByText("Terminals are not enabled")).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('[data-testid="hub-new"]')).toHaveCount(0);
  });

  test("at 1000px the label collapses and the pill stays", async ({ page }) => {
    await page.setViewportSize({ width: 1000, height: 720 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await twoTerms(page, TERM_ID);
    await page.goto(`${BASE}/`);
    await expect(page.locator('[data-testid="door-badge-terminals"]')).toBeVisible({ timeout: 20_000 });
    const w = await page.locator(`${DOOR} .kb-door__label`).evaluate((el) => el.getBoundingClientRect().width);
    expect(w).toBeLessThanOrEqual(1);
  });

  for (const width of [861, 915, 1000]) {
    test(`six doors fit at ${width}px: no sideways page scroll, bar inside the viewport`, async ({ page }) => {
      await page.setViewportSize({ width, height: 720 });
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await twoTerms(page, TERM_ID);
      await page.goto(`${BASE}/`);
      await expect(page.locator(DOOR)).toBeVisible({ timeout: 20_000 });
      const fit = await page.evaluate(() => ({
        inner: window.innerWidth,
        doc: document.documentElement.scrollWidth,
        right: Math.max(...[...document.querySelectorAll(".kb-doors .kb-door")].map((e) => e.getBoundingClientRect().right)),
      }));
      expect(fit.doc, "document scrollWidth").toBeLessThanOrEqual(fit.inner);
      expect(fit.right, "last door right edge").toBeLessThanOrEqual(fit.inner);
    });
  }
});

// HUBHOST - launching is an action of the hub: the New session button, the
// ?launch=1&resume=<sid> deep link (opens, never launches), the strip-once rule.
const SID = "sid-e2e-resume";

async function mockLaunch(page: Page): Promise<Array<Record<string, unknown>>> {
  const posted: Array<Record<string, unknown>> = [];
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    posted.push(JSON.parse(route.request().postData() ?? "{}") as Record<string, unknown>);
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: TERM_ID }) });
  });
  return posted;
}

async function mockSession(page: Page): Promise<void> {
  await page.route(`**/api/sessions/${SID}`, (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        id: "d1",
        kb: "mem",
        artifact_id: "a1",
        session_id: SID,
        started_at: 1760000000,
        ended_at: 1760000010,
        duration_ms: 10000,
        message_count: 1,
        memory_count: 0,
        source_relative: "t.html",
        display_name: "Synthetic resume session",
        harness: "codex",
        cwd: "/synthetic/resume",
        checks: [],
        unnamed_edits: [],
        unnamed_edits_total: 0,
        memory_ids: [],
      }),
    }),
  );
}

const VIEWPORTS = [
  { name: "desktop", width: 1280, height: 720 },
  { name: "phone", width: 390, height: 844 },
];

test.describe("HUBHOST launcher in the hub", () => {
  for (const vp of VIEWPORTS) {
    test(`New session at ${vp.name}: confirm shows cwd and harness, one POST, lands on /terminals/<id>`, async ({ page }) => {
      await page.setViewportSize({ width: vp.width, height: vp.height });
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      const posted = await mockLaunch(page);
      await page.goto(`${BASE}/terminals`);
      const btn = page.locator('[data-testid="hub-new"]');
      await expect(btn).toBeVisible({ timeout: 20_000 });
      expect((await btn.boundingBox())!.height).toBeGreaterThanOrEqual(vp.name === "phone" ? 43 : 30);
      await btn.click();
      await expect(page.locator('[data-testid="launch-dialog"]')).toBeVisible();
      if (vp.name === "phone") await expect(page.locator("[data-kb-sheet]")).toHaveAttribute("data-detent", "full");
      await page.locator('[data-testid="launch-cwd"]').fill("/synthetic/new");
      await page.locator('[data-testid="launch-harness-claude"]').click();
      await page.locator('[data-testid="launch-review"]').click();
      await expect(page.locator('[data-testid="launch-confirm-cwd"]')).toContainText("/synthetic/new");
      await expect(page.locator('[data-testid="launch-confirm-harness"]')).toContainText("Claude");
      expect(posted).toEqual([]);
      await page.locator('[data-testid="launch-confirm"]').click();
      await expect.poll(() => posted.length).toBe(1);
      expect(posted[0]).toEqual({ harness: "claude", cwd: "/synthetic/new" });
      await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`), { timeout: 15_000 });
    });

    test(`deep link at ${vp.name}: opens prefilled from the session row, strips the URL, never launches, reload does not reopen`, async ({ page }) => {
      await page.setViewportSize({ width: vp.width, height: vp.height });
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      const posted = await mockLaunch(page);
      await mockSession(page);
      await page.goto(`${BASE}/terminals?launch=1&resume=${SID}&harness=grok&cwd=/evil`);
      await expect(page.locator('[data-testid="launch-dialog"]')).toBeVisible({ timeout: 20_000 });
      // launch/resume are consumed and `cwd` is not a hub param; `harness` is a
      // hub FILTER param so it is kept (and never reaches the dialog).
      await expect(page).toHaveURL(/\/terminals\?harness=grok$/);
      await expect(page.locator('[data-testid="launch-review"]')).toBeEnabled({ timeout: 15_000 });
      await page.locator('[data-testid="launch-review"]').click();
      await expect(page.locator('[data-testid="launch-confirm-cwd"]')).toContainText("/synthetic/resume");
      await expect(page.locator('[data-testid="launch-confirm-harness"]')).toContainText("Codex");
      expect(posted).toEqual([]);
      await page.reload();
      await expect(page.locator('[data-testid="hub-new"]')).toBeVisible({ timeout: 20_000 });
      await expect(page.locator('[data-testid="launch-dialog"]')).toHaveCount(0);
      expect(posted).toEqual([]);
    });
  }

  test("deep link with an unknown session shows the error and no launch path", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const posted = await mockLaunch(page);
    await page.route("**/api/sessions/sid-e2e-unknown", (route) =>
      route.fulfill({ status: 404, contentType: "application/json", body: "{}" }),
    );
    await page.goto(`${BASE}/terminals?launch=1&resume=sid-e2e-unknown`);
    await expect(page.locator('[data-testid="launch-prefill-error"]')).toContainText("Unknown session", { timeout: 20_000 });
    await expect(page.locator('[data-testid="launch-review"]')).toBeDisabled();
    expect(posted).toEqual([]);
  });

  test("deep link with a failing session read is an error with Retry, not Unknown", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await page.route("**/api/sessions/sid-e2e-500", (route) =>
      route.fulfill({ status: 500, contentType: "application/json", body: "{}" }),
    );
    await page.goto(`${BASE}/terminals?launch=1&resume=sid-e2e-500`);
    const err = page.locator('[data-testid="launch-prefill-error"]');
    await expect(err).toContainText("Could not load that session", { timeout: 20_000 });
    await expect(err).not.toContainText("Unknown");
    await expect(page.locator('[data-testid="launch-prefill-retry"]')).toBeVisible();
  });

  test("a problem+json refusal from the launch route is shown by its title and detail", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "POST") return route.fallback();
      return route.fulfill({
        status: 429,
        contentType: "application/problem+json",
        body: JSON.stringify({ type: "urn:example:refused", title: "Too many terminals", detail: "limit is 3" }),
      });
    });
    await page.goto(`${BASE}/terminals`);
    await page.locator('[data-testid="hub-new"]').click();
    await page.locator('[data-testid="launch-cwd"]').fill("/synthetic/new");
    await page.locator('[data-testid="launch-review"]').click();
    await page.locator('[data-testid="launch-confirm"]').click();
    await expect(page.locator('[data-testid="launch-error"]')).toHaveText("Too many terminals: limit is 3");
    await expect(page.locator('[data-testid="launch-confirm-view"]')).toBeVisible();
  });
});

// HUBPROMPT - the optional first prompt: confirm-view field, one-line rule, and
// the text never leaves the page (not in the POST body, not in the URL).
test.describe("HUBPROMPT first prompt in the launch flow", () => {
  for (const vp of VIEWPORTS) {
    test(`at ${vp.name}: a typed prompt is not sent to the server and the URL stays clean`, async ({ page }) => {
      await page.setViewportSize({ width: vp.width, height: vp.height });
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      const posted = await mockLaunch(page);
      const urls: string[] = [];
      page.on("request", (r) => urls.push(r.url() + (r.postData() ?? "")));
      await page.goto(`${BASE}/terminals`);
      await page.locator('[data-testid="hub-new"]').click();
      await page.locator('[data-testid="launch-cwd"]').fill("/synthetic/new");
      await page.locator('[data-testid="launch-review"]').click();
      await page.locator('[data-testid="launch-first-prompt"]').fill("echo synthetic-prompt-text");
      await expect(page.locator('[data-testid="launch-confirm-prompt"]')).toHaveText("First prompt: 26 characters");
      await expect(page.locator('[data-testid="launch-confirm-view"] dl')).not.toContainText("synthetic-prompt-text");
      await expect(page.locator('[data-testid="launch-confirm-prompt"]')).not.toContainText("synthetic-prompt-text");
      await page.locator('[data-testid="launch-confirm"]').click();
      await expect.poll(() => posted.length).toBe(1);
      expect(Object.keys(posted[0]).sort()).toEqual(["cwd", "harness"]);
      await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`), { timeout: 15_000 });
      expect(urls.filter((u) => u.includes("synthetic-prompt-text"))).toEqual([]);
    });
  }

  test("a multi-line prompt shows the caption and disables Launch", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const posted = await mockLaunch(page);
    await page.goto(`${BASE}/terminals`);
    await page.locator('[data-testid="hub-new"]').click();
    await page.locator('[data-testid="launch-cwd"]').fill("/synthetic/new");
    await page.locator('[data-testid="launch-review"]').click();
    await page.locator('[data-testid="launch-first-prompt"]').fill("first\nsecond");
    await expect(page.locator('[data-testid="launch-first-prompt-issue"]')).toContainText("One line only");
    await expect(page.locator('[data-testid="launch-confirm"]')).toBeDisabled();
    expect(posted).toEqual([]);
  });
});

// HUBSWITCH - the switcher column on /terminals/:id and the `[`/`]`/`n`/`N` keys.
// Four terms in two projects: A blocked (p1), B = the fixture terminal (p1),
// C (p2), D ended (p2). Chromium desktop; the phone case asserts the column is absent.
const SW_A = "t-sw-a";
const SW_C = "t-sw-c";
const SW_D = "t-sw-d";

// The column opens by default only at >= 1600px; the 1280px cases ask for it.
async function columnOpen(page: Page): Promise<void> {
  await page.addInitScript(() => {
    if (window.localStorage.getItem("kb-term-switch-open") === null) window.localStorage.setItem("kb-term-switch-open", "1");
  });
}

async function switchTerms(page: Page): Promise<void> {
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        terms: [
          row(SW_A, { cwd: "/synthetic/p1", blocked: true, started_unix: 1760000100 }),
          row(TERM_ID, { cwd: "/synthetic/p1", started_unix: 1760000300 }),
          row(SW_C, { cwd: "/synthetic/p2", started_unix: 1760000200 }),
          row(SW_D, { cwd: "/synthetic/p2", pane_dead: true, started_unix: 1760000400 }),
        ],
      }),
    });
  });
}

test.describe("HUBSWITCH switcher column", () => {
  test("groups This project / Everywhere with the blocked row first; ] steps to the next live terminal", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await columnOpen(page);
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await switchTerms(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    const col = page.locator('[data-testid="hub-switcher"]');
    await expect(col).toBeVisible({ timeout: 20_000 });
    const here = page.locator('[data-testid="switch-this"] [data-switch-row]');
    await expect(here).toHaveCount(2);
    await expect(here.first()).toHaveAttribute("data-term", SW_A);
    await expect(here.first()).toHaveAttribute("data-tier", "needs");
    await expect(page.locator(`[data-testid="switch-this"] [data-term="${TERM_ID}"]`)).toHaveAttribute("aria-current", "page");
    await expect(page.locator('[data-testid="switch-everywhere"] [data-switch-row]')).toHaveCount(1);
    await expect(page.locator('[data-testid="switch-ended"] summary')).toHaveText("Ended (1)");
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    // Focus leaves the pane (the toggle is a plain button), then ] goes next: A, B | C.
    await page.locator('[data-testid="hub-switch-toggle"]').focus();
    await page.keyboard.press("]");
    await expect(page).toHaveURL(new RegExp(`/terminals/${SW_C}$`));
  });

  test("below 1600px the column starts collapsed, and the keys still work", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await switchTerms(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator('[data-testid="hub-switch-toggle"]')).toHaveAttribute("aria-expanded", "false", { timeout: 20_000 });
    await expect(page.locator('[data-testid="hub-switcher"]')).toHaveCount(0);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await page.locator('[data-testid="hub-switch-toggle"]').focus();
    await page.keyboard.press("n");
    await expect(page).toHaveURL(new RegExp(`/terminals/${SW_A}$`));
  });

  test("n from outside the pane lands on the blocked terminal", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await columnOpen(page);
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await switchTerms(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator('[data-testid="hub-switcher"]')).toBeVisible({ timeout: 20_000 });
    await page.locator('[data-testid="hub-switch-toggle"]').focus();
    await page.keyboard.press("n");
    await expect(page).toHaveURL(new RegExp(`/terminals/${SW_A}$`));
  });

  test("typing ] into the terminal viewport does not change the URL and reaches the terminal", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await columnOpen(page);
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await switchTerms(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await page.locator("[data-kb-term]").click();
    await page.keyboard.type("]");
    await expect.poll(() => stats.inputs.some((f) => f.includes('"data":"]"'))).toBe(true);
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
  });

  test("the toggle collapses the column and the choice survives a reload", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await columnOpen(page);
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await switchTerms(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator('[data-testid="hub-switcher"]')).toBeVisible({ timeout: 20_000 });
    await page.locator('[data-testid="hub-switch-toggle"]').click();
    await expect(page.locator('[data-testid="hub-switcher"]')).toHaveCount(0);
    await page.reload();
    await expect(page.locator('[data-testid="hub-switch-toggle"]')).toHaveAttribute("aria-expanded", "false", { timeout: 20_000 });
    await expect(page.locator('[data-testid="hub-switcher"]')).toHaveCount(0);
  });

  test("no column at 390px", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await switchTerms(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator("[data-kb-term-viewport]")).toBeVisible({ timeout: 30_000 });
    await expect(page.locator('[data-testid="hub-switcher"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="hub-switch-toggle"]')).toHaveCount(0);
  });
});

// HUBACT — row actions on /terminals. The daemon is stubbed at the route layer
// (list, launch, kill) so an ended row and the terminal cap can be produced
// without a harness: this pins the browser wiring, the real routes are covered
// by the terminal stack specs. CHROMIUM desktop only.
test.describe("HUBACT hub row actions", () => {
  const LIVE = "t-live";
  const DEAD = "t-dead";
  const sid = (id: string) => (id === DEAD ? "s-dead" : "s-live");

  async function stub(page: Page, opts: { cap: boolean }) {
    const terms = [row(LIVE, { session_id: sid(LIVE) }), row(DEAD, { pane_dead: true, session_id: sid(DEAD) })];
    const kills: string[] = [];
    const launches: unknown[] = [];
    await page.route("**/api/terms", async (route) => {
      const req = route.request();
      if (req.method() === "GET") {
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms }) });
      }
      launches.push(req.postDataJSON());
      if (opts.cap) {
        return route.fulfill({
          status: 429,
          contentType: "application/problem+json",
          body: JSON.stringify({
            type: "urn:kb:errors:terminal-cap",
            title: "Too Many Requests",
            detail: "terminal limit reached: 1 of 1 live terminals; end one first",
          }),
        });
      }
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: "t-new" }) });
    });
    await page.route("**/api/terms/*/kill", async (route) => {
      const id = route.request().url().split("/").slice(-2)[0];
      kills.push(id);
      const i = terms.findIndex((t) => t.id === id);
      if (i >= 0) terms.splice(i, 1);
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ exit_code: null }) });
    });
    return { kills, launches };
  }

  test("Remove an ended row asks first and the row leaves the Ended group", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const s = await stub(page, { cap: false });
    await page.goto(`${BASE}/terminals`);
    const ended = page.locator('[data-testid="hub-ended"]');
    await expect(ended).toBeVisible({ timeout: 20_000 });
    expect(await ended.evaluate((d) => (d as HTMLDetailsElement).open)).toBe(false);
    await ended.locator("summary").click();
    const item = ended.locator(`[data-testid="hub-item"][data-term="${DEAD}"]`);
    await item.locator('[data-testid="kb-term-end"]').click();
    await page.locator(".confirm__cancel").click();
    await page.waitForTimeout(300);
    expect(s.kills).toEqual([]);
    await item.locator('[data-testid="kb-term-end"]').click();
    await page.locator(".confirm__go").click();
    await expect(page.locator('[data-testid="hub-ended"]')).toHaveCount(0, { timeout: 15_000 });
    expect(s.kills).toEqual([DEAD]);
    await expect(page.locator(`[data-testid="hub-item"][data-term="${LIVE}"]`)).toBeVisible();
  });

  test("Restart at the terminal cap shows the cap toast and changes nothing", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const s = await stub(page, { cap: true });
    await page.goto(`${BASE}/terminals`);
    const ended = page.locator('[data-testid="hub-ended"]');
    await ended.locator("summary").click({ timeout: 20_000 });
    const item = ended.locator(`[data-testid="hub-item"][data-term="${DEAD}"]`);
    await item.locator('[data-testid="hub-actions-menu"]').click();
    await item.locator('[data-testid="hub-act-restart"]').click();
    await expect(page.getByText(/Terminal limit reached: terminal limit reached/)).toBeVisible({ timeout: 15_000 });
    expect(s.launches).toEqual([{ harness: "omp", cwd: "/synthetic", resume_sid: "s-dead" }]);
    expect(s.kills).toEqual([]);
    await expect(page).toHaveURL(/\/terminals$/);
    await expect(item).toBeVisible();
  });

  test("Duplicate lands on the new terminal; Copy attach command writes text only", async ({ page, context }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const s = await stub(page, { cap: false });
    await page.goto(`${BASE}/terminals`);
    const item = page.locator(`[data-testid="hub-live"] [data-testid="hub-item"][data-term="${LIVE}"]`);
    await item.locator('[data-testid="hub-actions-menu"]').click({ timeout: 20_000 });
    await item.locator('[data-testid="hub-act-copy"]').click();
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe(`kb-term attach ${LIVE}`);
    expect(s.launches).toEqual([]);
    await item.locator('[data-testid="hub-actions-menu"]').click();
    await item.locator('[data-testid="hub-act-duplicate"]').click();
    await expect(page).toHaveURL(/\/terminals\/t-new$/, { timeout: 15_000 });
    expect(s.launches).toEqual([{ harness: "omp", cwd: "/synthetic" }]);
  });
});
