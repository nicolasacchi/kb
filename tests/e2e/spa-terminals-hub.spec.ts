import { test, expect, type Browser, type BrowserContext, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { fakeTermMeta, installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// HUBDOOR — the Terminals door (first Spine door, admitted callers only), the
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
    // TERMUI: the state is the run badge's word (a mark alone never says it), and it leads the link's name.
    await expect(rows.first()).toHaveAttribute("data-run", "needs");
    await expect(rows.first().locator('[data-testid="run-badge"]')).toContainText("needs you");
    // The link is named by what it shows (no aria-label over its content).
    await expect(rows.first()).not.toHaveAttribute("aria-label", /.*/);
    for (const part of [/needs you/, /starting…/, /Waiting for you/]) await expect(rows.first()).toHaveAccessibleName(part);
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
    test(`five doors fit at ${width}px: no sideways page scroll, bar inside the viewport`, async ({ page }) => {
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

// With no stored choice the column is the 44 px mini rail at every width; the cases about the list ask for it.
async function columnOpen(page: Page): Promise<void> {
  await page.addInitScript(() => {
    if (window.localStorage.getItem("kb-term-switch-open") === null) window.localStorage.setItem("kb-term-switch-open", "1");
  });
}

/** The peek card's screen read, answered with a fixed synthetic tail (a rail mark that takes focus may ask for it). */
async function screenRead(page: Page, seen: string[] = []): Promise<string[]> {
  await page.route("**/api/terms/*/read", (route) => {
    seen.push(/\/api\/terms\/([^/]+)\/read/.exec(route.request().url())?.[1] ?? "");
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ text: "line one\nline two\n", truncated: false }),
    });
  });
  return seen;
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
    // TERMUI: a row says what its terminal is doing: the run state in a word, then the headline.
    await expect(here.first()).toHaveAttribute("data-run", "needs");
    await expect(here.first().locator('[data-testid="run-badge"]')).toContainText("needs you");
    await expect(here.first().locator('[data-testid="switch-headline"]')).toHaveText("Waiting for you");
    await expect(page.locator(`[data-testid="switch-this"] [data-term="${TERM_ID}"]`)).toHaveAttribute("aria-current", "page");
    await expect(page.locator(`[data-testid="switch-this"] [data-term="${TERM_ID}"] [data-testid="run-badge"]`)).toHaveAttribute("data-run", "working");
    await expect(page.locator('[data-testid="switch-this"] [data-testid="switch-group-summary"]')).toHaveText("1 needs you · 1 working");
    await expect(page.locator('[data-testid="switch-everywhere"] [data-switch-row]')).toHaveCount(1);
    await expect(page.locator('[data-testid="switch-everywhere"] [data-testid="switch-group-summary"]')).toHaveText("1 working");
    await expect(page.locator('[data-testid="switch-tally"]')).toBeVisible();
    await expect(page.locator('[data-testid="switch-ended"] summary')).toHaveText("Ended (1)");
    await expect(page.locator('[data-testid="hub-switch-toggle"]')).toHaveAttribute("aria-label", "Collapse terminals");
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    // Focus leaves the pane (the toggle is a plain button), then ] goes next: A, B | C.
    await page.locator('[data-testid="hub-switch-toggle"]').focus();
    await page.keyboard.press("]");
    await expect(page).toHaveURL(new RegExp(`/terminals/${SW_C}$`));
  });

  // TERMUI: two modes only. Nothing stored (or "0") is the 44 px mini rail, at 1280 exactly as at 1920.
  for (const width of [1280, 1920]) {
    test(`with no stored choice the column is the mini rail at ${width}px, and the keys still work`, async ({ page }) => {
      await page.setViewportSize({ width, height: 800 });
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await switchTerms(page);
      await screenRead(page);
      await page.goto(`${BASE}/terminals/${TERM_ID}`);
      const toggle = page.locator('[data-testid="hub-switch-toggle"]');
      await expect(toggle).toHaveAttribute("aria-expanded", "false", { timeout: 20_000 });
      await expect(toggle).toHaveAttribute("aria-label", "Expand terminals");
      await expect(page.locator('[data-testid="hub-switcher"]')).toHaveCount(0);
      await expect(page.locator('[data-testid="hub-frame"]')).toHaveAttribute("data-rail", "1");
      const rail = page.locator('[data-testid="hub-rail"]');
      await expect(rail).toBeVisible();
      const side = (await page.locator(".kb-hubframe__side").boundingBox())!;
      expect(Math.abs(side.width - 44), `side column width ${side.width}`).toBeLessThanOrEqual(1);
      // One mark per live terminal in the list's order: this project (needs you first), everywhere. The ended one
      // is in the button after them.
      const marks = rail.locator('[data-testid="hub-rail-mark"]');
      await expect(marks).toHaveCount(3);
      expect(await marks.evaluateAll((els) => els.map((e) => e.getAttribute("data-term")))).toEqual([SW_A, TERM_ID, SW_C]);
      expect(await marks.evaluateAll((els) => els.map((e) => e.getAttribute("data-run")))).toEqual(["needs", "working", "working"]);
      await expect(rail.locator('[data-testid="hub-rail-ended"]')).toHaveText("1");
      await expect(rail.locator('[data-testid="hub-rail-sep"]')).toHaveCount(2);
      await expect(rail.locator('[data-testid="hub-rail-needs"]')).toContainText("1");
      await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
      await toggle.focus();
      await page.keyboard.press("n");
      await expect(page).toHaveURL(new RegExp(`/terminals/${SW_A}$`));
      // The keys never open the list or store a choice.
      await expect(page.locator('[data-testid="hub-switcher"]')).toHaveCount(0);
      expect(await page.evaluate(() => window.localStorage.getItem("kb-term-switch-open"))).toBeNull();
    });
  }

  // TERMUI: a rail mark IS the switch (a link to its terminal). It used to open the list and store that choice.
  test("a rail mark switches terminal: a history push, the list stays closed and no choice is stored", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await switchTerms(page);
    await screenRead(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    const mark = (id: string) => page.locator(`[data-testid="hub-rail-mark"][data-term="${id}"]`);
    await expect(mark(TERM_ID)).toHaveAttribute("aria-current", "page", { timeout: 20_000 });
    await expect(mark(SW_C)).toHaveAttribute("href", `/terminals/${SW_C}`);
    await expect(mark(SW_C)).not.toHaveAttribute("aria-current", /.*/);
    // The name is the mark's own (title, run word, project): no native tooltip, the hover preview names it.
    // (Attention words may follow: ", asks for you" / ", finished".)
    await expect(mark(SW_C)).toHaveAccessibleName(/^starting…, working, p2/);
    await expect(mark(SW_A)).toHaveAccessibleName(/^starting…, needs you, p1/);
    await expect(mark(SW_C)).not.toHaveAttribute("title", /.*/);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    const before = await page.evaluate(() => history.length);

    await mark(SW_C).click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${SW_C}$`));
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-term", SW_C);
    await expect(mark(SW_C)).toHaveAttribute("aria-current", "page");
    await expect(mark(TERM_ID)).not.toHaveAttribute("aria-current", /.*/);
    await expect(page.locator('[data-testid="hub-switcher"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="hub-switch-toggle"]')).toHaveAttribute("aria-expanded", "false");
    await expect(page.locator('[data-testid="hub-rail"]')).toBeVisible();
    expect(await page.evaluate(() => window.localStorage.getItem("kb-term-switch-open"))).toBeNull();
    expect(await page.evaluate(() => history.length)).toBe(before + 1);
    await page.goBack();
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await expect(mark(TERM_ID)).toHaveAttribute("aria-current", "page");
  });

  // LISTMARKS: a tile says which terminal it is (two letters of its own), and nothing on it covers anything else.
  test("every rail tile has its own letters, clear of its state and its dot, inside the 44 px column", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const names = ["Wide MW widgets", "Wide MW wagons", "Fix login"];
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [SW_A, TERM_ID, SW_C].map((id, i) =>
            row(id, { cwd: "/synthetic/p1", blocked: i === 0, label: names[i], pinned: false, started_unix: 1760000100 + i }),
          ),
        }),
      });
    });
    await screenRead(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    const marks = page.locator('[data-testid="hub-rail-mark"]');
    await expect(marks).toHaveCount(3, { timeout: 20_000 });
    const column = (await page.locator(".kb-hubframe__side").boundingBox())!;
    expect(Math.abs(column.width - 44)).toBeLessThanOrEqual(1);
    const seen: string[] = [];
    for (let i = 0; i < 3; i += 1) {
      const tile = marks.nth(i);
      const text = tile.locator('[data-testid="hub-rail-letters"]');
      seen.push((await text.textContent()) ?? "");
      expect(await text.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(12);
      const box = (await tile.boundingBox())!;
      const letters = (await text.boundingBox())!;
      const state = (await tile.locator(".kb-statemark").boundingBox())!;
      expect(box.x, "tile left").toBeGreaterThanOrEqual(column.x);
      expect(box.x + box.width, "tile right").toBeLessThanOrEqual(column.x + column.width);
      expect(letters.x, "letters left").toBeGreaterThanOrEqual(box.x);
      expect(letters.x + letters.width, "letters right").toBeLessThanOrEqual(box.x + box.width);
      expect(letters.y + letters.height, "letters end above the state").toBeLessThanOrEqual(state.y + 0.5);
      const dot = tile.locator('[data-testid="hub-rail-dot"]');
      if ((await dot.count()) > 0) {
        const d = (await dot.boundingBox())!;
        expect(d.y + d.height, "the dot ends above the state").toBeLessThanOrEqual(state.y);
      }
    }
    expect(new Set(seen).size, seen.join(" ")).toBe(3);
    expect(seen).toContain("FL");
  });

  test("the ended button opens the list at its ended terminals, with the focus there", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await switchTerms(page);
    await screenRead(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    const button = page.getByRole("button", { name: "1 ended: show them" });
    await expect(button).toBeVisible({ timeout: 20_000 });
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await button.click();
    await expect(page.locator('[data-testid="hub-switcher"]')).toBeVisible();
    await expect(page.locator('[data-testid="switch-ended"]')).toHaveAttribute("open", /.*/);
    const row = page.locator(`[data-switch-row][data-term="${SW_D}"]`);
    await expect(row).toBeFocused();
    await expect(row).toBeInViewport();
    // Nothing was switched, and the list is stored as open just as by its handle.
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    expect(await page.evaluate(() => window.localStorage.getItem("kb-term-switch-open"))).toBe("1");
  });

  test("the rail is one tab stop: arrows, Home and End move between marks; the foot links lead to the launcher and the list page", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await switchTerms(page);
    await screenRead(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    const mark = (id: string) => page.locator(`[data-testid="hub-rail-mark"][data-term="${id}"]`);
    await expect(mark(TERM_ID)).toHaveAttribute("aria-current", "page", { timeout: 20_000 });
    // Roving tabindex: the open terminal's mark is the stop until focus is inside the rail.
    await expect(page.locator('[data-testid="hub-rail-mark"][tabindex="0"]')).toHaveCount(1);
    await expect(mark(TERM_ID)).toHaveAttribute("tabindex", "0");
    await mark(TERM_ID).focus();
    await page.keyboard.press("ArrowDown");
    await expect(mark(SW_C)).toBeFocused();
    await page.keyboard.press("Home");
    await expect(mark(SW_A)).toBeFocused();
    await page.keyboard.press("End");
    await expect(mark(SW_C)).toBeFocused();
    // The ended ones are the next Tab stop.
    await page.keyboard.press("Tab");
    await expect(page.locator('[data-testid="hub-rail-ended"]')).toBeFocused();
    await mark(SW_C).focus();
    await page.keyboard.press("Home");
    await expect(mark(SW_A)).toBeFocused();
    await page.keyboard.press("ArrowUp");
    await expect(mark(SW_A)).toBeFocused();
    // Moving focus never switched terminal.
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await expect(page.locator('[data-testid="hub-rail-new"]')).toHaveAttribute("href", `/terminals?launch=1&from=${TERM_ID}`);
    await expect(page.locator('[data-testid="hub-rail-new"]')).toHaveAccessibleName("New session");
    await expect(page.locator('[data-testid="hub-rail-all"]')).toHaveAccessibleName("All terminals");
    await page.locator('[data-testid="hub-rail-all"]').click();
    await expect(page).toHaveURL(/\/terminals$/);
    await expect(page.locator('[data-testid="hub-page"]')).toBeVisible();
  });

  test("the list is one Tab away when the open terminal has ended and Completed is folded; unfolded, the open terminal's row is the stop", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await columnOpen(page);
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await screenRead(page);
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [
            row(SW_A, { cwd: "/synthetic/p1", started_unix: 1760000100 }),
            row(TERM_ID, { cwd: "/synthetic/p1", pane_dead: true, started_unix: 1760000300 }),
            row(SW_C, { cwd: "/synthetic/p2", started_unix: 1760000200 }),
          ],
        }),
      });
    });
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    const col = page.locator('[data-testid="hub-switcher"]');
    const ended = col.locator('[data-testid="switch-ended"]');
    await expect(ended.locator("summary")).toHaveText("Ended (1)", { timeout: 20_000 });
    await expect(ended).not.toHaveAttribute("open", /.*/);
    await expect(ended.locator(`[data-term="${TERM_ID}"]`)).toHaveAttribute("aria-current", "page");
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    // One stop, on a row that shows: the open terminal's own row is folded away.
    const stop = col.locator('[data-switch-row][tabindex="0"]');
    await expect(stop).toHaveCount(1);
    await expect(stop).toHaveAttribute("data-term", SW_A);
    const toggle = page.locator('[data-testid="hub-switch-toggle"]');
    await toggle.focus();
    await page.keyboard.press("Tab");
    await expect(col.locator(`[data-term="${SW_A}"]`)).toBeFocused();

    await toggle.focus();
    await ended.locator("summary").click();
    await expect(ended).toHaveAttribute("open", /.*/);
    await expect(stop).toHaveCount(1);
    await expect(stop).toHaveAttribute("data-term", TERM_ID);
    await ended.locator("summary").click();
    await expect(stop).toHaveAttribute("data-term", SW_A);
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
    const toggle = page.locator('[data-testid="hub-switch-toggle"]');
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await expect(toggle).toHaveAttribute("aria-label", "Collapse terminals");
    await expect(page.locator('[data-testid="hub-rail"]')).toHaveCount(0);
    await toggle.click();
    await expect(page.locator('[data-testid="hub-switcher"]')).toHaveCount(0);
    // Collapsed is the mini rail, never an empty handle column.
    await expect(page.locator('[data-testid="hub-rail"]')).toBeVisible();
    await expect(toggle).toHaveAttribute("aria-label", "Expand terminals");
    expect(await page.evaluate(() => window.localStorage.getItem("kb-term-switch-open"))).toBe("0");
    await page.reload();
    await expect(page.locator('[data-testid="hub-switch-toggle"]')).toHaveAttribute("aria-expanded", "false", { timeout: 20_000 });
    await expect(page.locator('[data-testid="hub-switcher"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="hub-rail"]')).toBeVisible();
    // And back: the handle opens the list and stores that.
    await page.locator('[data-testid="hub-switch-toggle"]').click();
    await expect(page.locator('[data-testid="hub-switcher"]')).toBeVisible();
    await expect(page.locator('[data-testid="hub-rail"]')).toHaveCount(0);
    expect(await page.evaluate(() => window.localStorage.getItem("kb-term-switch-open"))).toBe("1");
  });

  test("no column at 390px", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await switchTerms(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator("[data-kb-term-viewport]")).toBeVisible({ timeout: 30_000 });
    await expect(page.locator('[data-testid="hub-switcher"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="hub-switch-toggle"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="hub-rail"]')).toHaveCount(0);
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

  test("Remove an ended row asks first and the row leaves its project's Completed group", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const s = await stub(page, { cap: false });
    await page.goto(`${BASE}/terminals`);
    // Both terminals share one project: its Completed group is folded while something still runs there.
    const ended = page.locator('[data-testid="hub-group-ended"]');
    await expect(ended).toBeVisible({ timeout: 20_000 });
    await expect(ended.locator("summary")).toHaveText("Ended (1)");
    expect(await ended.evaluate((d) => (d as HTMLDetailsElement).open)).toBe(false);
    await ended.locator("summary").click();
    const item = ended.locator(`[data-testid="hub-item"][data-term="${DEAD}"]`);
    await item.locator('[data-testid="kb-term-end"]').click();
    await page.locator(".confirm__cancel").click();
    await page.waitForTimeout(300);
    expect(s.kills).toEqual([]);
    await item.locator('[data-testid="kb-term-end"]').click();
    await page.locator(".confirm__go").click();
    await expect(page.locator('[data-testid="hub-group-ended"]')).toHaveCount(0, { timeout: 15_000 });
    expect(s.kills).toEqual([DEAD]);
    await expect(page.locator(`[data-testid="hub-item"][data-term="${LIVE}"]`)).toBeVisible();
  });

  test("Restart at the terminal cap shows the cap toast and changes nothing", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const s = await stub(page, { cap: true });
    await page.goto(`${BASE}/terminals`);
    const ended = page.locator('[data-testid="hub-group-ended"]');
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
    const item = page.locator(`[data-testid="hub-group-live"] [data-testid="hub-item"][data-term="${LIVE}"]`);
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

// TERMUI — /terminals is always grouped by project: a header that says how the project is doing, its running
// terminals, then its completed ones folded underneath (shown at once when nothing runs there). A row says what
// its terminal is doing. Synthetic rows; the live-status read is stubbed so every headline is the fixture's.
// CHROMIUM desktop only (the phone layout of the same data is in spa-terminals-hub-phone.spec.ts).
test.describe("TERMUI hub page grouped by project", () => {
  const G_NEEDS = "t-grp-needs";
  const G_WORK = "t-grp-work";
  const G_IDLE = "t-grp-idle";
  const G_DEAD = "t-grp-dead";
  const G_OK = "t-grp-ok";
  const G_FAIL = "t-grp-fail";
  const SID_WORK = "sid-e2e-grp-work";
  const SID_IDLE = "sid-e2e-grp-idle";

  const liveRow = (sid: string, o: Record<string, unknown>) => ({
    session_id: sid,
    harness: "omp",
    holder: "agent",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: 1760000000,
    since_secs: 10,
    resume: "",
    blocked: false,
    ...o,
  });

  async function grouped(page: Page): Promise<void> {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [
            row(G_NEEDS, { cwd: "/synthetic/alpha", blocked: true, started_unix: 1760000100 }),
            row(G_WORK, { cwd: "/synthetic/alpha", session_id: SID_WORK, started_unix: 1760000300 }),
            row(G_DEAD, { cwd: "/synthetic/alpha", pane_dead: true, started_unix: 1760000050 }),
            row(G_IDLE, { cwd: "/synthetic/beta", session_id: SID_IDLE, state: "waiting", started_unix: 1760000200 }),
            row(G_OK, { cwd: "/synthetic/gamma", pane_dead: true, exit_code: 0, started_unix: 1760000400 }),
            row(G_FAIL, { cwd: "/synthetic/gamma", pane_dead: true, exit_code: 2, started_unix: 1760000350 }),
          ],
        }),
      });
    });
    await page.route("**/api/sessions/live-status", (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          sessions: [
            liveRow(SID_WORK, { term: G_WORK, last_tool: "Bash", name: "Synthetic parser refactor", name_source: "native", status: { model: "synth-model", branch: "feat/synthetic", context_pct: 42, cost_usd: 1.5 } }),
            liveRow(SID_IDLE, { term: G_IDLE, state: "waiting", last_line: "Synthetic last line of the turn" }),
          ],
        }),
      }),
    );
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator('[data-testid="hub-group"]')).toHaveCount(3, { timeout: 20_000 });
  }

  const item = (page: Page, id: string) => page.locator(`[data-testid="hub-item"][data-term="${id}"]`);

  test("projects in attention order, each with its state word and counts; Completed folds only where something still runs", async ({ page }) => {
    await grouped(page);
    // The removed flat lists are gone for good.
    await expect(page.locator('[data-testid="hub-live"], [data-testid="hub-ended"]')).toHaveCount(0);
    const groups = page.locator('[data-testid="hub-groups"] > [data-testid="hub-group"]');
    expect(await groups.evaluateAll((els) => els.map((e) => `${e.getAttribute("data-project")}:${e.getAttribute("data-run")}`))).toEqual([
      "alpha:needs",
      "beta:idle",
      "gamma:ended",
    ]);
    const group = (project: string) => page.locator(`[data-testid="hub-group"][data-project="${project}"]`);
    await expect(page.getByRole("region", { name: "alpha" })).toHaveCount(1);
    await expect(group("alpha").locator('[data-testid="hub-group-run"]')).toHaveText("needs you");
    await expect(group("alpha").locator('[data-testid="hub-group-summary"]')).toHaveText("1 needs you · 1 working · 1 ended");
    await expect(group("beta").locator('[data-testid="hub-group-run"]')).toHaveText("idle");
    await expect(group("beta").locator('[data-testid="hub-group-summary"]')).toHaveText("1 idle");
    await expect(group("gamma").locator('[data-testid="hub-group-run"]')).toHaveText("ended");
    await expect(group("gamma").locator('[data-testid="hub-group-summary"]')).toHaveText("2 ended");

    // Running terminals first (needs you leads), completed ones in a <details> under them.
    const liveIds = (project: string) =>
      group(project).locator('[data-testid="hub-group-live"] [data-testid="hub-item"]').evaluateAll((els) => els.map((e) => e.getAttribute("data-term")));
    expect(await liveIds("alpha")).toEqual([G_NEEDS, G_WORK]);
    expect(await liveIds("beta")).toEqual([G_IDLE]);
    await expect(group("beta").locator('[data-testid="hub-group-ended"]')).toHaveCount(0);
    await expect(group("gamma").locator('[data-testid="hub-group-live"]')).toHaveCount(0);
    const alphaDone = group("alpha").locator('details[data-testid="hub-group-ended"]');
    await expect(alphaDone.locator("summary")).toHaveText("Ended (1)");
    await expect(alphaDone).toHaveJSProperty("open", false);
    await expect(item(page, G_DEAD)).toBeHidden();
    // A project with nothing running shows its completed terminals at once.
    const gammaDone = group("gamma").locator('details[data-testid="hub-group-ended"]');
    await expect(gammaDone.locator("summary")).toHaveText("Ended (2)");
    await expect(gammaDone).toHaveJSProperty("open", true);
    await expect(item(page, G_OK)).toBeVisible();

    // The tally counts every terminal by state, whatever the filter.
    const tally = page.locator('[data-testid="hub-tally"]');
    await expect(tally.getByRole("img", { name: "Terminals by state" })).toBeVisible();
    expect(await tally.locator(".kb-chart__entry").evaluateAll((els) => els.map((e) => `${e.getAttribute("data-run")} ${(e.textContent ?? "").replace(/\s+/g, " ").trim()}`))).toEqual([
      "needs needs you 1",
      "working working 1",
      "idle idle 1",
      "ended ended 3",
    ]);
    await page.goto(`${BASE}/terminals?project=beta`);
    await expect(page.locator('[data-testid="hub-group"]')).toHaveCount(1, { timeout: 20_000 });
    await expect(page.locator('[data-testid="hub-tally"] .kb-chart__entry')).toHaveCount(4);

    // Under the groups: End all live and Clear ended, in words, never inside a group.
    await page.goto(`${BASE}/terminals`);
    const tools = page.locator('[data-testid="hub-tools"]');
    await expect(tools.locator('[data-testid="hub-end-all"]')).toBeVisible({ timeout: 20_000 });
    const clear = tools.locator('[data-testid="hub-clear-ended"]');
    await expect(clear).toHaveAccessibleName("Clear ended");
    await expect(clear.locator("svg")).toHaveCount(1);
    await expect(page.locator('[data-testid="hub-group"] [data-testid="hub-clear-ended"]')).toHaveCount(0);
    // Both edges in one read: a project above the button can still change its height.
    const gap = () =>
      page.evaluate(() => {
        const all = document.querySelectorAll('[data-testid="hub-groups"] > [data-testid="hub-group"]');
        const button = document.querySelector('[data-testid="hub-tools"] [data-testid="hub-clear-ended"]')!;
        return button.getBoundingClientRect().top - all[all.length - 1].getBoundingClientRect().bottom;
      });
    await expect.poll(gap, { message: "Clear ended sits under the last project" }).toBeGreaterThanOrEqual(-0.5);
    await clear.click();
    await expect(page.getByRole("dialog")).toContainText("Remove 3 ended terminals");
  });

  test("a row says what its terminal is doing: name, run badge, headline, facts, and one accessible name", async ({ page }) => {
    await grouped(page);
    const link = (id: string) => item(page, id).locator('[data-testid="hub-row"]');
    // Working, bound, named by the harness: the last tool is the headline and the reported facts follow.
    const work = link(G_WORK);
    await expect(work).toHaveAttribute("data-run", "working");
    await expect(work.locator(".kb-hub__name")).toHaveText("Synthetic parser refactor");
    await expect(work.locator('[data-testid="hub-harness"]')).toHaveText("omp");
    const badge = work.locator('[data-testid="run-badge"]');
    await expect(badge).toHaveAttribute("data-run", "working");
    await expect(badge.locator(".kb-runbadge__word")).toHaveText("working");
    // The word is the state's one announcement: the mark beside it is hidden from assistive tech, so it is
    // no image to it either (no role, no name).
    await expect(badge.getByRole("img")).toHaveCount(0);
    const mark = badge.locator('[data-state="working"]');
    await expect(mark).toHaveCount(1);
    await expect(mark).toHaveAttribute("aria-hidden", "true");
    await expect(mark).not.toHaveAttribute("role", /.*/);
    await expect(work.locator('[data-testid="hub-headline"]')).toHaveText("Last tool started: Bash");
    const facts = work.locator('[data-testid="hub-facts"]');
    await expect(facts.locator('[data-fact="model"]')).toHaveText("synth-model");
    await expect(facts.locator('[data-fact="branch"]')).toHaveText("feat/synthetic");
    await expect(facts.locator('[data-fact="cost"]')).toHaveText("$1.50");
    await expect(facts.locator('[data-fact="context"]')).toContainText("Context 42%");
    await expect(facts.locator('[data-fact="started"]')).toHaveText(/^started .+/);
    // One accessible name, the row's own content (no aria-label over it): state, name, headline.
    const named = async (row: Locator, parts: RegExp[]): Promise<void> => {
      await expect(row).not.toHaveAttribute("aria-label", /.*/);
      for (const part of parts) await expect(row).toHaveAccessibleName(part);
    };
    await named(work, [/working/, /Synthetic parser refactor/, /Last tool started: Bash/]);

    // Idle: the turn's last line. Needs you: the request (here only the daemon's flag, so the stock line).
    await named(link(G_IDLE), [/idle/, /beta/, /Synthetic last line of the turn/]);
    await expect(link(G_IDLE).locator('[data-testid="hub-headline"]')).toHaveText("Synthetic last line of the turn");
    await named(link(G_NEEDS), [/needs you/, /starting…/, /Waiting for you/]);
    await expect(link(G_NEEDS).locator('[data-testid="run-badge"]')).toHaveAttribute("data-run", "needs");

    // Ended: how it exited; a dead unbound terminal is named by its project, never "starting…".
    await named(link(G_OK), [/ended/, /gamma/, /Exited cleanly/]);
    await named(link(G_FAIL), [/ended/, /gamma/, /Exited with code 2/]);
    await expect(link(G_OK).locator('[data-testid="hub-facts"] [data-fact="model"]')).toHaveCount(0);
    await page.locator('[data-testid="hub-group"][data-project="alpha"] [data-testid="hub-group-ended"] summary').click();
    await named(link(G_DEAD), [/ended/, /alpha/, /Ended/]);
    await expect(link(G_DEAD)).not.toHaveAccessibleName(/starting…/);

    // The removed columns stay removed: no leading state mark, no trailing age, no meta line.
    await expect(page.locator(".kb-hub__lead, .kb-hub__state, .kb-hub__meta, .kb-hub__age, .kb-hub__main, .kb-hub__ended-wrap")).toHaveCount(0);
    // Every row still opens its terminal.
    await work.click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${G_WORK}$`));
  });
});

// TERMUI — the hover preview. Resting the pointer on ANOTHER terminal's rail mark shows one card (a tooltip,
// portalled to body) with that terminal's name, state, headline and the tail of its screen; leaving the mark
// or pressing Escape puts it away, and the open terminal's own mark never shows one. The screen read is
// stubbed with fixed text. CHROMIUM desktop only (a phone has no hover and no column).
test.describe("TERMPEEK hover preview on the rail", () => {
  const PEEK_OTHER = "t-peek-other";
  const PEEK_SID = "sid-e2e-peek";
  const TITLE = "Synthetic parser refactor";

  async function openTwo(page: Page): Promise<string[]> {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [row(TERM_ID, { cwd: "/synthetic/p1" }), row(PEEK_OTHER, { cwd: "/synthetic/p2", session_id: PEEK_SID })],
        }),
      });
    });
    await page.route("**/api/sessions/live-status", (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          sessions: [
            {
              session_id: PEEK_SID,
              harness: "omp",
              holder: "agent",
              state: "working",
              source: "hook",
              confidence: "observed",
              since_unix: 1760000000,
              since_secs: 10,
              resume: "",
              blocked: false,
              term: PEEK_OTHER,
              last_tool: "Bash",
              name: TITLE,
              name_source: "native",
            },
          ],
        }),
      }),
    );
    const reads = await screenRead(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await expect(page.locator('[data-testid="hub-rail-mark"]')).toHaveCount(2);
    return reads;
  }

  test("another terminal's mark shows its name, state, headline and screen tail; leaving the mark hides it; the open terminal's mark shows none", async ({ page }) => {
    const reads = await openTwo(page);
    const other = page.locator(`[data-testid="hub-rail-mark"][data-term="${PEEK_OTHER}"]`);
    const own = page.locator(`[data-testid="hub-rail-mark"][data-term="${TERM_ID}"]`);
    const peek = page.locator('[data-testid="term-peek"]');
    await expect(own).toHaveAttribute("aria-current", "page");
    await expect(peek).toHaveCount(0);

    await other.hover();
    await expect(peek).toBeVisible();
    await expect(peek).toHaveCount(1);
    await expect(peek).toHaveAttribute("role", "tooltip");
    await expect(peek).toHaveAttribute("data-term", PEEK_OTHER);
    await expect(peek.locator(".kb-termpeek__title")).toHaveText(TITLE);
    await expect(peek.locator('[data-testid="run-badge"]')).toHaveAttribute("data-run", "working");
    await expect(peek.locator('[data-testid="term-peek-headline"]')).toHaveText("Last tool started: Bash");
    // The facts are one line of text (harness · project · model · …): the project is in it.
    await expect(peek.locator('[data-testid="term-peek-facts"]')).toContainText("p2");
    const screen = peek.locator('[data-testid="term-peek-screen"]');
    await expect(screen).toContainText("line two");
    expect(await screen.evaluate((el) => el.tagName)).toBe("PRE");
    expect(await screen.evaluate((el) => el.textContent)).toBe("line one\nline two");
    // A tooltip: portalled to body and inside the window.
    expect(await peek.evaluate((el) => el.parentElement === document.body)).toBe(true);
    const pb = (await peek.boundingBox())!;
    expect(pb.x, "card left").toBeGreaterThanOrEqual(0);
    expect(pb.x + pb.width, "card right").toBeLessThanOrEqual(1280 + 0.5);
    expect(pb.y + pb.height, "card bottom").toBeLessThanOrEqual(800 + 0.5);
    // While it shows it re-reads the screen (every 2 s); nothing else ever asks.
    await expect.poll(() => reads.length, { timeout: 10_000 }).toBeGreaterThanOrEqual(2);

    // The card can be read with the pointer on it: from the mark onto the card it stays.
    await page.mouse.move(pb.x + pb.width / 2, pb.y + pb.height / 2, { steps: 6 });
    await page.waitForTimeout(400);
    await expect(peek).toBeVisible();

    // Pointer away, off the mark AND off the card (the far corner of the terminal): the card goes.
    const pane = (await page.locator("[data-kb-term]").boundingBox())!;
    const away = { x: pane.x + pane.width - 20, y: pane.y + pane.height - 20 };
    expect(away.x > pb.x + pb.width || away.y > pb.y + pb.height, "the point is really off the card").toBe(true);
    await page.mouse.move(away.x, away.y, { steps: 6 });
    await expect(peek).toHaveCount(0);

    // Back on the mark it shows again; from there straight onto the open terminal's own mark it goes and no
    // card takes its place (a trigger reached while a card shows would show at once, so this needs no sleep).
    await other.hover();
    await expect(peek).toBeVisible();
    await own.hover();
    await expect(peek).toHaveCount(0);
    expect(new Set(reads), "only the other terminal's screen was ever read").toEqual(new Set([PEEK_OTHER]));
    // The preview is not navigation.
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
  });

  test("Escape puts the card away until the mark is left; a press on the mark switches without a card", async ({ page }) => {
    await openTwo(page);
    const other = page.locator(`[data-testid="hub-rail-mark"][data-term="${PEEK_OTHER}"]`);
    const peek = page.locator('[data-testid="term-peek"]');
    await other.hover();
    await expect(peek).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(peek).toHaveCount(0);
    // Leave and come back: it may show again.
    const pane = (await page.locator("[data-kb-term]").boundingBox())!;
    await page.mouse.move(pane.x + pane.width - 20, pane.y + pane.height - 20);
    await other.hover();
    await expect(peek).toBeVisible();
    // The press dismisses the card and the link still opens its terminal.
    await other.click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${PEEK_OTHER}$`));
    await expect(peek).toHaveCount(0);
  });

  test("a click on the card opens the terminal it previews", async ({ page }) => {
    await openTwo(page);
    const other = page.locator(`[data-testid="hub-rail-mark"][data-term="${PEEK_OTHER}"]`);
    const peek = page.locator('[data-testid="term-peek"]');
    await other.hover();
    await expect(peek).toBeVisible();
    const pb = (await peek.boundingBox())!;
    await page.mouse.move(pb.x + pb.width / 2, pb.y + pb.height / 2, { steps: 6 });
    await expect(peek).toBeVisible();
    await page.mouse.click(pb.x + pb.width / 2, pb.y + pb.height / 2);
    await expect(page).toHaveURL(new RegExp(`/terminals/${PEEK_OTHER}$`));
    await expect(peek).toHaveCount(0);
  });
});

// A terminal's label, pin and program title belong to the terminal: every browser shows the same ones.
// `fakeTermMeta` is the one runner and daemon behind all the pages of a test; browser A is the test's own
// context, browser B a second one, so nothing in B can come from A's localStorage. CHROMIUM desktop only.
test.describe("ROAM labels, pins and program titles are the same in every browser", () => {
  const OTHER = "t-roam-2";
  const LABELS_KEY = "kb-term-labels";
  type Meta = ReturnType<typeof fakeTermMeta>;

  const others: BrowserContext[] = [];
  test.afterEach(async () => {
    await Promise.all(others.splice(0).map((c) => c.close()));
  });

  async function browserB(browser: Browser): Promise<BrowserContext> {
    const ctx = await browser.newContext();
    others.push(ctx);
    return ctx;
  }

  /** Open `path` on the shared runner. `reads()` counts this page's list reads answered so far. */
  async function open(page: Page, meta: Meta, path = "/terminals"): Promise<{ page: Page; reads: () => number }> {
    let reads = 0;
    await page.setViewportSize({ width: 1600, height: 900 });
    await columnOpen(page);
    await installFakeTerminal(page, { total: 300, seedLines: 100, meta });
    await page.route("**/api/terms", async (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [
            row(TERM_ID, { grid_owner: "local:1", started_unix: 1760000100, ...meta.fields(TERM_ID) }),
            row(OTHER, { grid_owner: "local:1", started_unix: 1760000200, ...meta.fields(OTHER) }),
          ],
        }),
      });
      reads += 1;
    });
    await page.goto(`${BASE}${path}`);
    await page.evaluate(() => {
      (window as unknown as { __roamDocument?: boolean }).__roamDocument = true;
    });
    return { page, reads: () => reads };
  }

  /** The document `open` loaded is still the one on screen: nothing reloaded it. */
  const neverReloaded = (page: Page) => page.evaluate(() => (window as unknown as { __roamDocument?: boolean }).__roamDocument === true);

  /**
   * An event makes every page read the list again, and this one's read is answered. A PATCH a page sends
   * because of an earlier read is on record by then.
   */
  async function readAgain(meta: Meta, on: { reads: () => number }): Promise<void> {
    const before = on.reads();
    await meta.changed(OTHER);
    await expect.poll(on.reads, { message: "the event made the page read the list again" }).toBeGreaterThan(before);
  }

  /** A label this browser kept by itself, there before the app first runs and not put back by a reload. */
  async function localLabel(page: Page, label: string): Promise<void> {
    await page.addInitScript(
      ([key, value]) => {
        if (sessionStorage.getItem("roam-seeded") !== null) return;
        sessionStorage.setItem("roam-seeded", "1");
        localStorage.setItem(key, value);
      },
      [LABELS_KEY, JSON.stringify([[TERM_ID, label]])],
    );
  }

  const stored = (page: Page) => page.evaluate((k) => localStorage.getItem(k), LABELS_KEY);
  const item = (page: Page, id: string) => page.locator(`[data-testid="hub-item"][data-term="${id}"]`);
  const nameOf = (page: Page, id: string) => item(page, id).locator(".kb-hub__name");
  const pinOf = (page: Page, id: string) => item(page, id).locator('[data-testid="hub-pin"]');
  const hubOrder = (page: Page) => page.locator('[data-testid="hub-item"]').evaluateAll((els) => els.map((e) => e.getAttribute("data-term")));
  const columnRow = (page: Page, id: string) => page.locator(`[data-testid="hub-switcher"] [data-switch-row][data-term="${id}"]`);

  async function rename(page: Page, id: string, label: string): Promise<void> {
    await item(page, id).locator('[data-testid="hub-actions-menu"]').click();
    await item(page, id).locator('[data-testid="hub-act-rename"]').click();
    const input = item(page, id).locator('[data-testid="hub-rename-input"]');
    await input.fill(label);
    await input.press("Enter");
  }

  test("a rename in one browser shows in the other without a reload: in the row, the title bar and the switchers", async ({ page, browser }) => {
    const meta = fakeTermMeta();
    const b = await browserB(browser);
    await open(page, meta);
    const { page: bHub } = await open(await b.newPage(), meta);
    const { page: bTerm } = await open(await b.newPage(), meta, `/terminals/${TERM_ID}`);
    await expect(nameOf(bHub, TERM_ID)).toHaveText("starting…", { timeout: 20_000 });
    await expect(bTerm.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await expect(columnRow(bTerm, TERM_ID).locator(".kb-hubsw__name")).toHaveText("starting…");
    await expect(page.locator('[data-testid="hub-prefs-note"]')).toHaveText("Labels and pins are the same on every device.");

    await rename(page, TERM_ID, "Release train");
    await expect(nameOf(page, TERM_ID)).toHaveText("Release train");
    await expect(nameOf(bHub, TERM_ID)).toHaveText("Release train");
    await expect(nameOf(bHub, OTHER)).toHaveText("starting…");
    await expect(bTerm.locator('[data-testid="kb-term-name"]')).toHaveText("Release train");
    await expect(columnRow(bTerm, TERM_ID).locator(".kb-hubsw__name")).toHaveText("Release train");
    await bTerm.locator('[data-testid="kb-term-switcher-btn"]').click();
    await expect(bTerm.locator(`[data-testid="kb-term-switcher-row"][data-term="${TERM_ID}"] .kb-term-switcher__title`)).toHaveText("Release train");

    expect(meta.patches, "one save, of the label alone").toEqual([{ id: TERM_ID, body: { label: "Release train", name_session: true } }]);
    expect(await neverReloaded(bHub), "B's list is the document it opened").toBe(true);
    expect(await neverReloaded(bTerm), "B's terminal is the document it opened").toBe(true);
    // Neither browser keeps a copy of its own.
    expect(await stored(page)).toBeNull();
    expect(await stored(bHub)).toBeNull();
  });

  test("a pin and an unpin in one browser show in the other without a reload: pressed, and the order", async ({ page, browser }) => {
    const meta = fakeTermMeta();
    const b = await browserB(browser);
    await open(page, meta);
    const { page: bHub } = await open(await b.newPage(), meta);
    const { page: bTerm } = await open(await b.newPage(), meta, `/terminals/${TERM_ID}`);
    const columnOrder = () => bTerm.locator('[data-testid="switch-this"] [data-switch-row]').evaluateAll((els) => els.map((e) => e.getAttribute("data-term")));
    // Not pinned: the newest terminal leads.
    await expect.poll(() => hubOrder(bHub), { timeout: 20_000 }).toEqual([OTHER, TERM_ID]);
    await expect.poll(columnOrder, { timeout: 20_000 }).toEqual([OTHER, TERM_ID]);
    await expect(pinOf(bHub, TERM_ID)).toHaveAttribute("aria-pressed", "false");

    for (const [pressed, order] of [
      ["true", [TERM_ID, OTHER]],
      ["false", [OTHER, TERM_ID]],
    ] as const) {
      await pinOf(page, TERM_ID).click();
      for (const p of [page, bHub]) {
        await expect(pinOf(p, TERM_ID)).toHaveAttribute("aria-pressed", pressed);
        await expect.poll(() => hubOrder(p)).toEqual(order);
        await expect(pinOf(p, OTHER)).toHaveAttribute("aria-pressed", "false");
      }
      await expect.poll(columnOrder).toEqual(order);
      await expect(columnRow(bTerm, TERM_ID).locator('[data-testid="switch-pin"]')).toHaveCount(pressed === "true" ? 1 : 0);
    }
    expect(meta.patches).toEqual([
      { id: TERM_ID, body: { pinned: true } },
      { id: TERM_ID, body: { pinned: false } },
    ]);
    expect(await neverReloaded(bHub)).toBe(true);
    expect(await neverReloaded(bTerm)).toBe(true);
  });

  test("a label this browser kept is sent once and forgotten, shows in the other browser, and a reload sends nothing", async ({ page, browser }) => {
    const meta = fakeTermMeta();
    const { page: bHub } = await open(await (await browserB(browser)).newPage(), meta);
    await expect(nameOf(bHub, TERM_ID)).toHaveText("starting…", { timeout: 20_000 });

    await localLabel(page, "local");
    const a = await open(page, meta);
    await expect(nameOf(page, TERM_ID)).toHaveText("local", { timeout: 20_000 });
    await expect(nameOf(bHub, TERM_ID)).toHaveText("local");
    await expect.poll(() => stored(page), { message: "the browser's own copy is gone" }).toBeNull();
    await readAgain(meta, a);
    expect(meta.patches, "sent once").toEqual([{ id: TERM_ID, body: { label: "local" } }]);

    await page.reload();
    await expect(nameOf(page, TERM_ID)).toHaveText("local", { timeout: 20_000 });
    await readAgain(meta, a);
    expect(meta.patches, "the reload sent nothing").toHaveLength(1);
    expect(await stored(page)).toBeNull();
  });

  test("the terminal's own label wins over the one this browser kept, which is dropped and never sent", async ({ page }) => {
    const meta = fakeTermMeta();
    meta.set(TERM_ID, { label: "from the host" });
    await localLabel(page, "local");
    const a = await open(page, meta);
    await expect(nameOf(page, TERM_ID)).toHaveText("from the host", { timeout: 20_000 });
    await expect.poll(() => stored(page), { message: "the browser's own copy is gone" }).toBeNull();
    await readAgain(meta, a);
    await expect(nameOf(page, TERM_ID)).toHaveText("from the host");
    expect(meta.patches).toEqual([]);
  });

  test("a rename the server does not take shows at once, then gives the old name back and says why", async ({ page }) => {
    const meta = fakeTermMeta();
    meta.set(TERM_ID, { label: "old name" });
    await open(page, meta);
    await expect(nameOf(page, TERM_ID)).toHaveText("old name", { timeout: 20_000 });

    meta.refuse(502);
    const answer = meta.hold();
    await rename(page, TERM_ID, "new name");
    await expect(nameOf(page, TERM_ID)).toHaveText("new name");
    answer();
    await expect(page.locator('[data-kb-toast="err"] .kb-toast__msg')).toHaveText(
      "The label was not saved, so the old one is back: the terminal runner gave no answer",
    );
    await expect(nameOf(page, TERM_ID)).toHaveText("old name");
    expect(meta.patches, "one try").toEqual([{ id: TERM_ID, body: { label: "new name", name_session: true } }]);
    expect(await stored(page), "the refused label is not kept here either").toBeNull();
  });

  test("with an older runner a label stays in the browser that set it, and nothing is sent", async ({ page, browser }) => {
    const meta = fakeTermMeta({ old: true });
    const a = await open(page, meta);
    const b = await open(await (await browserB(browser)).newPage(), meta);
    await expect(nameOf(b.page, TERM_ID)).toHaveText("starting…", { timeout: 20_000 });
    await expect(page.locator('[data-testid="hub-prefs-note"]')).toHaveText("Labels and pins stay in this browser.", { timeout: 20_000 });

    await rename(page, TERM_ID, "only here");
    await expect(nameOf(page, TERM_ID)).toHaveText("only here");
    expect(await stored(page)).toBe(JSON.stringify([[TERM_ID, "only here"]]));
    await readAgain(meta, a);
    await readAgain(meta, b);
    await expect(nameOf(page, TERM_ID)).toHaveText("only here");
    await expect(nameOf(b.page, TERM_ID)).toHaveText("starting…");
    expect(meta.patches).toEqual([]);
    expect(await stored(page), "the label is still this browser's").toBe(JSON.stringify([[TERM_ID, "only here"]]));
  });

  test("a title the program sets while no panel is open names the row in both browsers at the next list read", async ({ page, browser }) => {
    const meta = fakeTermMeta();
    await open(page, meta);
    const { page: bHub } = await open(await (await browserB(browser)).newPage(), meta);
    for (const p of [page, bHub]) await expect(nameOf(p, TERM_ID)).toHaveText("starting…", { timeout: 20_000 });

    meta.set(TERM_ID, { title: "Synthetic indexing run" });
    // The list is read again because of ANOTHER terminal: a title has no event of its own.
    await meta.changed(OTHER);
    for (const p of [page, bHub]) {
      await expect(nameOf(p, TERM_ID)).toHaveText("Synthetic indexing run");
      await expect(nameOf(p, OTHER)).toHaveText("starting…");
      expect(await neverReloaded(p)).toBe(true);
    }
    expect(meta.patches, "a title is never saved as a label").toEqual([]);
  });
});

// ELSEWHERE - one session outside kb and one helper inside a terminal, as the daemon names them (`place`).
const OUT_SID = "sid-e2e-outside";
const HELPER_SID = "sid-e2e-helper";

function liveRow(sid: string, o: Record<string, unknown> = {}) {
  return {
    session_id: sid,
    harness: "claude",
    holder: "human",
    state: "waiting",
    source: "hook",
    confidence: "observed",
    since_unix: 1760000000,
    since_secs: 10,
    resume: "",
    blocked: false,
    ...o,
  };
}

/** The session outside kb is idle, or asks; the helper works. Call after the fake terminal, whose own answer this replaces. */
async function elsewhere(page: Page, asks: () => boolean): Promise<void> {
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        sessions: [
          liveRow(OUT_SID, {
            place: "outside",
            name: "Synthetic outside session",
            project: "synthetic",
            ...(asks()
              ? { holder: "agent", state: "working", blocked: true, blocked_since_unix: 1760000000, request: { kind: "question", question: "Which synthetic colour?" } }
              : { last_line: "The synthetic work is done." }),
          }),
          liveRow(HELPER_SID, { place: "inside", name: "Synthetic helper", harness: "omp", holder: "agent", state: "working" }),
        ],
      }),
    }),
  );
}

test.describe("ELSEWHERE: what runs in no terminal of kb", () => {
  test("a closed line under the projects; a question opens it and counts once in the menu; the row leads to the session", async ({ page }) => {
    let asks = false;
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await twoTerms(page, null);
    await elsewhere(page, () => asks);
    await page.goto(`${BASE}/terminals`);
    const group = page.locator('[data-testid="hub-elsewhere"]');
    await expect(group.locator("summary")).toHaveText("Running elsewhere (1)", { timeout: 20_000 });
    await expect(group).not.toHaveAttribute("open", /.*/);
    const helpers = page.locator('[data-testid="hub-helpers"]');
    await expect(helpers.locator("summary")).toHaveText("1 helper inside your terminals");
    await expect(helpers).not.toHaveAttribute("open", /.*/);
    await expect(page.locator('[data-testid="door-badge-terminals"]')).toHaveCount(0);

    // From the keyboard, like any other line that folds.
    await group.locator("summary").focus();
    await page.keyboard.press("Enter");
    await expect(group.getByText("The synthetic work is done.")).toBeVisible();
    await expect(group.getByRole("button")).toHaveCount(0);

    asks = true;
    await page.reload();
    await expect(group.getByText("Which synthetic colour?")).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('[data-testid="door-badge-terminals"]')).toHaveText("1");
    await expect(page.locator('[data-testid="header-waiting"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="hub-needs-filter"]')).toHaveAccessibleName("Needs you, 1");
    await group.locator('[data-testid="elsewhere-row"]').click();
    await expect(page).toHaveURL(new RegExp(`/sessions/${OUT_SID}$`));
  });

  test("the small menu leads to the boards, and the lit door there is Terminals", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await twoTerms(page, null);
    await page.goto(`${BASE}/terminals`);
    await page.locator('[data-testid="hub-more"]').click();
    await page.locator('[data-testid="hub-boards"]').click();
    await expect(page).toHaveURL(/\/slates$/);
    await expect(page.locator(DOOR)).toHaveAttribute("aria-current", "page");
  });
});
