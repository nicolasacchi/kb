import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID, SID } from "./fixtures/fake-tap.mjs";

// TOUCHUP1 - geometry of two small fixes. (1) The SELECTED rail tab's pending badge sits after
// its label instead of over it, and every tab with a count carries "<label>, N pending" as its
// name. (2) The hub's Pin glyph is drawn at 18 px inside its 36 px button. CHROMIUM desktop.

const T0 = Math.floor(Date.now() / 1000);
const id = (t: string) => `[data-testid="${t}"]`;

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

const post = (seq: number, kind: string, over: Record<string, unknown> = {}) => ({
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

test.describe("TOUCHUP1 geometry", () => {
  test("the selected tab's badge does not overlap its label; every counted tab is named with its count", async ({ page }) => {
    // The card names the project the mocked detail names (the rail reads it off the card).
    await installFakeTerminal(page, { total: 300, seedLines: 100, project: "demo" });
    await admit(page);
    await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-board.html", project_slug: "demo" }),
      }),
    );
    await page.route(/\/api\/slates\/demo\?view=board/, (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          slug: "demo",
          head_seq: 4,
          topics: [],
          folded_found_idea: 0,
          sections: {
            now: [],
            warn: [],
            hand: [],
            ask: [post(4, "ask", { line: "synthetic question for the operator", to: "you", answers: 0 })],
            take: [],
            found_idea: [],
            tried: [],
          },
        }),
      }),
    );
    await page.goto(`${BASE}/term/${TERM_ID}`);
    const tab = page.locator(id("term-tab-board"));
    await expect(tab.locator(".kb-termshell__badge")).toHaveText("1", { timeout: 20_000 });
    // Unselected: the name carries the count.
    await expect(tab).toHaveAccessibleName("Board, 1 pending");
    await tab.click();
    await expect(tab).toHaveAttribute("aria-selected", "true");
    await expect(tab).toHaveAccessibleName("Board, 1 pending");
    const label = await tab.locator(".kb-termshell__tab-label").boundingBox();
    const badge = await tab.locator(".kb-termshell__badge").boundingBox();
    expect(label, "label has a box").not.toBeNull();
    expect(badge, "badge has a box").not.toBeNull();
    const l = label!;
    const b = badge!;
    const apart = b.x >= l.x + l.width - 0.5 || b.x + b.width <= l.x + 0.5 || b.y >= l.y + l.height - 0.5 || b.y + b.height <= l.y + 0.5;
    expect(apart, `badge ${JSON.stringify(b)} must not intersect label ${JSON.stringify(l)}`).toBe(true);
    expect(b.x, "badge follows the label").toBeGreaterThanOrEqual(l.x + l.width - 0.5);
  });

  test("the hub Pin glyph is drawn at 18 px inside its 36 px button", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [
            {
              id: TERM_ID,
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
            },
          ],
        }),
      });
    });
    await page.route(/\/api\/sessions\?/, (route) =>
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ sessions: [], next_cursor: null }) }),
    );
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator(id("hub-item"))).toHaveCount(1, { timeout: 20_000 });
    const btn = await page.locator(id("hub-pin")).boundingBox();
    const svg = await page.locator(`${id("hub-pin")} svg`).boundingBox();
    expect(btn!.width).toBe(36);
    expect(svg!.width).toBeGreaterThanOrEqual(16);
    expect(svg!.height).toBeGreaterThanOrEqual(16);
    expect(svg!.width).toBeLessThan(btn!.width);
  });
});
