import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";

// BPH-B3 -- the 2026-12-22 blank-page outage, as a smoke. systemd-oomd killed a kb-term holder,
// the runner listed its leftover socket as `{id, stale: true}` with every fact null, and the SPA
// threw `cwd.split` inside NotifyHost (outside any error boundary), which unmounted the whole app.
// Here GET /api/terms serves that row (facts null, and a twin with the facts ABSENT), a dead pane
// and an unknown harness. Every page must still render, with no uncaught page error (the shared
// fixture in ./test.ts also fails the spec on one at teardown; the explicit listener below makes
// the assertion local and readable).

const T0 = 1_760_000_000;
const id = (t: string) => `[data-testid="${t}"]`;

/** Open the Completed group that holds `termId`. There is one per project, and it starts OPEN when
 * its project has nothing running, so a blind click on its summary could close it. */
async function openCompletedOf(page: Page, termId: string): Promise<void> {
  const group = page
    .locator(`details${id("hub-group-ended")}`)
    .filter({ has: page.locator(`${id("hub-item")}[data-term="${termId}"]`) });
  await expect(group).toHaveCount(1, { timeout: 30_000 });
  if (!(await group.evaluate((d) => (d as HTMLDetailsElement).open))) await group.locator("summary").click();
  await expect(group).toHaveJSProperty("open", true);
}

function live(termId: string, o: Record<string, unknown> = {}) {
  return {
    id: termId,
    harness: "omp",
    cwd: "/synthetic/live",
    started_unix: T0,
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

const STALE_NULL = {
  id: "x",
  harness: null,
  cwd: null,
  started_unix: null,
  resume_sid: null,
  pane_pid: null,
  cols: null,
  rows: null,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 0,
  anchor_pid: null,
  stale: true,
};
// The same stale row with the facts left out entirely instead of null.
const STALE_ABSENT = { id: "x2", stale: true };

async function mockTerms(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.continue();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        terms: [
          live("t-live"),
          STALE_NULL,
          STALE_ABSENT,
          live("t-dead", { pane_dead: true, exit_code: 137 }),
          live("t-weird", { harness: "mystery-harness" }),
        ],
      }),
    });
  });
}

test.describe("BPH-B3 stale / dead / unknown-harness terminal rows never blank the app", () => {
  test("the Terminals page lists them, and other routes still render", async ({ page }) => {
    const errs: string[] = [];
    page.on("pageerror", (e) => errs.push(String(e)));
    await mockTerms(page);

    await page.goto(`${BASE}/terminals`);
    await expect(page.locator("[data-kb-spine]")).toBeVisible({ timeout: 20_000 });
    await expect(page.locator(id("hub-page"))).toBeVisible();
    // The stale rows sort into their project's Completed group, as the dead pane does.
    for (const stale of ["x", "x2"]) {
      await openCompletedOf(page, stale);
      const row = page.locator(`${id("hub-item")}[data-term="${stale}"]`);
      await expect(row).toBeVisible();
      // A stale row offers Remove (never End): the leftover entry is cleared by a kill.
      await expect(row.locator(id("kb-term-end"))).toHaveText("Remove");
    }
    await openCompletedOf(page, "t-dead");
    await expect(page.locator(`${id("hub-item")}[data-term="t-dead"]`)).toBeVisible();
    // The live row and the unknown-harness row are listed as live, End offered.
    await expect(page.locator(`${id("hub-item")}[data-term="t-live"]`)).toBeVisible();
    const weird = page.locator(`${id("hub-item")}[data-term="t-weird"]`);
    await expect(weird).toBeVisible();
    await expect(weird.locator(id("kb-term-end"))).toHaveText("End");

    for (const path of ["/", "/sessions", "/settings"]) {
      await page.goto(`${BASE}${path}`);
      await expect(page.locator("[data-kb-spine]"), `the shell renders on ${path}`).toBeVisible({ timeout: 20_000 });
      await expect(page.locator("#root")).not.toBeEmpty();
    }
    expect(errs, "no uncaught page error").toEqual([]);
  });
});
