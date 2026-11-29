import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// NOTIFYWIRE - with the tab hidden, a terminal that needs the operator or
// finishes puts a count in the document title (no sound, no notification), and
// opening that terminal clears it. Both terminals and the live-status rows are
// synthetic route mocks; CHROMIUM desktop only.

const OTHER = "t-other";
const OTHER_SID = "spec-notify-other";

type Fx = { blocked: boolean; state: string };

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

const termRow = (id: string, sid: string) => ({
  id,
  harness: "claude",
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
  session_id: sid,
});

const liveRow = (sid: string, state: string, blocked: boolean) => ({
  session_id: sid,
  harness: "claude",
  holder: "agent",
  state,
  source: "hook",
  confidence: "observed",
  since_unix: 1760000000,
  since_secs: 10,
  resume: "",
  blocked,
});

test.describe("NOTIFYWIRE hidden-tab title", () => {
  test("a hidden tab shows the count for a blocked then finished terminal; opening it clears the count", async ({ page }) => {
    const fx: Fx = { blocked: false, state: "working" };
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    // Registered after the fixture, so these win: two bound terminals.
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ terms: [termRow(TERM_ID, SID), termRow(OTHER, OTHER_SID)] }),
      });
    });
    await page.route("**/api/sessions/live-status", (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          sessions: [liveRow(SID, "working", false), liveRow(OTHER_SID, fx.state, fx.blocked)],
        }),
      }),
    );
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator(`[data-testid="hub-row"][data-term="${OTHER}"]`)).toBeVisible({ timeout: 20_000 });
    const before = await page.evaluate(() => document.title);
    expect(before).not.toMatch(/^\(/);

    await page.evaluate(() => {
      Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
      document.dispatchEvent(new Event("visibilitychange"));
    });

    fx.blocked = true;
    const title = () => page.evaluate(() => document.title);
    await expect.poll(title, { timeout: 30_000 }).toMatch(/^\(1\) /);

    // Unblocked and the turn ended: still one terminal wants a look (finished, unseen).
    fx.blocked = false;
    fx.state = "waiting";
    await expect.poll(title, { timeout: 30_000 }).toMatch(/^\(1\) /);

    // Back in front of the operator: opening the terminal clears the count.
    await page.evaluate(() => {
      Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await page.locator(`[data-testid="hub-row"][data-term="${OTHER}"]`).click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${OTHER}$`));
    await expect.poll(title, { timeout: 15_000 }).not.toMatch(/^\(/);
  });
});
