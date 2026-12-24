import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// HUBFIX -- a "Clear" button inside a group's <summary> toggles the group instead of
// clearing, and the rail/banner geometry at the two widths between the 1200 px media
// rule and the 1280 px the visual spec measures. TERMUI: the button is "Clear
// completed", one for the whole page, in the tools row under the project groups (never
// inside a project's Completed <details>). CHROMIUM desktop only, fake tap.

const DEAD_A = "t-e2e-dead1";
const DEAD_B = "t-e2e-dead2";
const T0 = 1_760_000_000;
const id = (t: string) => `[data-testid="${t}"]`;

function row(termId: string, o: Record<string, unknown> = {}) {
  return {
    id: termId,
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

async function oneLiveTwoEnded(page: Page): Promise<void> {
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.continue();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        terms: [row(TERM_ID), row(DEAD_A, { pane_dead: true, exit_code: 0 }), row(DEAD_B, { pane_dead: true, exit_code: 1 })],
      }),
    });
  });
}

test.describe("HUBFIX Clear completed under the groups (not inside a Completed <summary>)", () => {
  for (const start of ["closed", "open"] as const) {
    test(`a mouse click activates it and does not toggle the group (starting ${start})`, async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await oneLiveTwoEnded(page);
      await page.goto(`${BASE}/terminals`);
      // One project with a running terminal: its Completed group starts folded.
      const group = page.locator(`details${id("hub-group-ended")}`);
      await expect(group).toHaveCount(1, { timeout: 20_000 });
      await expect(group.locator("summary")).toHaveText("Completed (2)");
      await expect(page.locator(`summary ${id("hub-clear-ended")}`)).toHaveCount(0);
      await expect(page.locator(`details ${id("hub-clear-ended")}`)).toHaveCount(0);
      await expect(page.locator(`${id("hub-tools")} > ${id("hub-clear-ended")}`)).toHaveText("Clear completed");
      if (start === "open") await group.locator("summary").click({ position: { x: 10, y: 10 } });
      await expect(group).toHaveJSProperty("open", start === "open");
      const btn = page.locator(id("hub-clear-ended"));
      await btn.evaluate((el) => {
        (window as unknown as { __clears: number }).__clears = 0;
        el.addEventListener("click", () => ((window as unknown as { __clears: number }).__clears += 1));
      });
      await btn.click();
      await expect(page.getByRole("dialog")).toBeVisible({ timeout: 5_000 });
      await expect(page.getByRole("dialog")).toContainText("Remove 2 ended terminals");
      expect(await page.evaluate(() => (window as unknown as { __clears: number }).__clears)).toBe(1);
      await expect(group).toHaveJSProperty("open", start === "open");
    });
  }

  // BPH-A4: a stale row is over as far as the page knows, so it says Remove and Clear completed
  // counts it. Both remove it reap-only, so a holder that answers after all is left running.
  test("a row that is only stale is a completed one: its action says Remove, and Clear completed counts it", async ({ page }) => {
    const STALE = "t-e2e-stale";
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.continue();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [row(TERM_ID), row(STALE, { stale: true }), row(DEAD_A, { pane_dead: true, exit_code: 0 }), row(DEAD_B, { pane_dead: true, exit_code: 1 })],
        }),
      });
    });
    await page.goto(`${BASE}/terminals`);
    const group = page.locator(`details${id("hub-group-ended")}`);
    await expect(group).toHaveCount(1, { timeout: 20_000 });
    const stale = page.locator(`${id("hub-item")}[data-term="${STALE}"]`);
    await expect(stale).toHaveCount(1);
    await expect(stale.locator(id("kb-term-end"))).toHaveAttribute("aria-label", /^Remove /);
    await expect(stale.getByRole("button", { name: /^End / })).toHaveCount(0);
    await page.locator(id("hub-clear-ended")).click();
    await expect(page.getByRole("dialog")).toContainText("Remove 3 ended terminals");
    await expect(page.getByRole("dialog")).not.toContainText("not answering");
  });

  test("clicking the summary toggles the group (no dialog) and Tab goes summary, End all live, then Clear completed while closed", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await oneLiveTwoEnded(page);
    await page.goto(`${BASE}/terminals`);
    const group = page.locator(`details${id("hub-group-ended")}`);
    await expect(group).toHaveCount(1, { timeout: 20_000 });
    const summary = group.locator("summary");
    // A folded group's rows are not tab stops: after the summary come the page's two tools, in DOM order.
    await expect(page.locator(id("hub-end-all"))).toBeEnabled();
    await summary.focus();
    await page.keyboard.press("Tab");
    await expect(page.locator(id("hub-end-all"))).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(page.locator(id("hub-clear-ended"))).toBeFocused();
    await summary.click({ position: { x: 10, y: 10 } });
    await expect(group).toHaveJSProperty("open", true);
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await summary.click({ position: { x: 10, y: 10 } });
    await expect(group).toHaveJSProperty("open", false);
  });

  for (const key of ["Enter", "Space"] as const) {
    test(`keyboard ${key} on it activates it once and leaves the group as it was`, async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await oneLiveTwoEnded(page);
      await page.goto(`${BASE}/terminals`);
      const group = page.locator(`details${id("hub-group-ended")}`);
      await expect(group).toHaveCount(1, { timeout: 20_000 });
      const btn = page.locator(id("hub-clear-ended"));
      await btn.evaluate((el) => {
        (window as unknown as { __clears: number }).__clears = 0;
        el.addEventListener("click", () => ((window as unknown as { __clears: number }).__clears += 1));
      });
      await btn.focus();
      await page.keyboard.press(key);
      await expect(page.getByRole("dialog")).toBeVisible({ timeout: 5_000 });
      expect(await page.evaluate(() => (window as unknown as { __clears: number }).__clears)).toBe(1);
      await expect(group).toHaveJSProperty("open", false);
    });
  }
});

// The widest state of the terminal page: a blocked terminal with the needs-you banner.
async function openBlocked(page: Page, rail: "open" | "mini" | "closed"): Promise<void> {
  await page.clock.setFixedTime(T0 * 1000);
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.continue();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ terms: [row(TERM_ID, { session_id: SID, blocked: true })] }),
    });
  });
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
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
            blocked: true,
            blocked_tool: "Bash",
            blocked_since_unix: T0 - 90,
            detail_reason: "Synthetic permission needed",
            last_tool: "Edit",
            last_tool_at: T0 - 20,
          },
        ],
      }),
    }),
  );
  await page.addInitScript((r) => {
    localStorage.setItem("kb-term-rail-open", r === "closed" ? "0" : "1");
    // TERMUI: the visible mode of the right rail (the 44 px strip when "1").
    localStorage.setItem("kb-term-rail-mini", r === "mini" ? "1" : "0");
  }, rail);
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(page.locator(id("term-shell"))).toHaveAttribute("data-kb-term-layout", "desktop", { timeout: 20_000 });
  await expect(page.locator(id("term-shell"))).toHaveAttribute("data-rail", rail);
  // TERMUI: with no stored choice the left column is the 44 px mini rail at every one of these widths
  // (it was a 25 px handle), so this is the page at its narrowest for the shell.
  await expect(page.locator(id("hub-rail"))).toBeVisible();
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.locator(id("needs-you"))).toBeVisible({ timeout: 25_000 });
}

// D3: the chrome.css rule that keeps the page from overflowing between 861 and 1280 px.
for (const width of [1201, 1240, 1280]) {
  test.describe(`HUBFIX geometry at ${width}x720 (banner shown)`, () => {
    test.use({ viewport: { width, height: 720 }, reducedMotion: "reduce" });
    for (const rail of ["open", "mini", "closed"] as const) {
      test(`no horizontal overflow with the rail ${rail}`, async ({ page }) => {
        await openBlocked(page, rail);
        const m = await page.evaluate(() => {
          const view = document.querySelector<HTMLElement>("main#main .view");
          const spine = document.querySelector<HTMLElement>(".kb-spine");
          const r = (s: string) => document.querySelector<HTMLElement>(s)?.getBoundingClientRect();
          return {
            inner: window.innerWidth,
            doc: document.documentElement.scrollWidth,
            view: view ? { sw: view.scrollWidth, cw: view.clientWidth } : null,
            spineRight: spine ? spine.getBoundingClientRect().right : 0,
            bannerRight: r('[data-testid="needs-you"]')?.right ?? 0,
            jumpRight: r('[data-testid="needs-you-jump"]')?.right ?? 0,
            railRight: r(".kb-termshell__rail")?.right ?? 0,
            miniRight: r('[data-testid="term-rail-mini"]')?.right ?? 0,
            sideRight: r(".kb-hubframe__side")?.right ?? 0,
            shellLeft: r('[data-testid="term-shell"]')?.left ?? 0,
          };
        });
        const why = JSON.stringify(m);
        expect(m.doc, `document scrollWidth ${why}`).toBeLessThanOrEqual(m.inner);
        expect(m.view?.sw, `view scrollWidth ${why}`).toBeLessThanOrEqual(m.view?.cw ?? 0);
        expect(m.spineRight, `spine fits ${why}`).toBeLessThanOrEqual(m.inner + 0.5);
        expect(m.bannerRight, `banner inside ${why}`).toBeLessThanOrEqual(m.inner + 0.5);
        expect(m.jumpRight, `banner button inside ${why}`).toBeLessThanOrEqual(m.inner + 0.5);
        if (rail === "open") expect(m.railRight, `rail inside ${why}`).toBeLessThanOrEqual(m.inner + 0.5);
        if (rail === "mini") {
          expect(m.miniRight, `mini strip drawn ${why}`).toBeGreaterThan(0);
          expect(m.miniRight, `mini strip inside ${why}`).toBeLessThanOrEqual(m.inner + 0.5);
        }
        // The left column owns its own track: it never lies over the shell.
        expect(m.sideRight, `left column beside the shell ${why}`).toBeLessThanOrEqual(m.shellLeft + 0.5);
      });
    }
  });
}
