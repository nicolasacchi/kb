import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { admitted, NOW, stubWorklog, week } from "./fixtures/worklog";

// Two ways of one made-up conversation, on the Terminals page and in the Worklog. The daemon of the suite has no
// terminal tier, so the lists are faked. What each place says is pinned in web/src; held here is what only a browser
// shows: no row moves when the links are there, a press goes to the other way, and a finger finds it.

const AT = 1760000000;
const WORDS = 'Another way, from message 12 of "Reader fonts"';
const link = { kind: "way", harness: "claude", session_id: "s-first", title: "Reader fonts", captured: true, left_at: { message_key: "m12", n: 12 }, by: "you", at_unix: AT, state: "opened", proof: "act" };

const row = (id: string, o: Record<string, unknown>): Record<string, unknown> => ({
  id,
  harness: "claude",
  cwd: "/synthetic/alpha",
  started_unix: AT,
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
  state: "working",
  blocked: false,
  label: null,
  pinned: false,
  title: null,
  way_count: 2,
  ...o,
});

const tops = (page: Page, testId: string): Promise<number[]> =>
  page.getByTestId(testId).evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().top)));

for (const vp of [
  { name: "computer", width: 1280, height: 720 },
  { name: "phone", width: 390, height: 844 },
]) {
  test.describe(`the ways of a conversation (${vp.name})`, () => {
    test.use({ viewport: { width: vp.width, height: vp.height } });

    test("a terminal says where it came from, with its row, and one press goes there", async ({ page }) => {
      await installFakeTerminal(page, { total: 10, seedLines: 10 });
      const terms = [row(TERM_ID, { session_id: "s-first", label: "Reader fonts" }), row("t-2", { session_id: "s-2", label: "Way two", started_unix: AT + 10, origin: link })];
      await page.route("**/api/terms", (r) => (r.request().method() === "GET" ? r.fulfill({ json: { terms } }) : r.fallback()));
      await page.goto(`${BASE}/terminals`);
      const second = page.locator('[data-testid="hub-item"][data-term="t-2"]');
      await expect(second).toBeVisible({ timeout: 20_000 });
      const first = await tops(page, "hub-item");
      await expect(second.getByTestId("ways-line")).toHaveText(WORDS);
      await expect(page.locator(`[data-testid="hub-item"][data-term="${TERM_ID}"]`).getByTestId("ways-count")).toHaveText("2 ways");
      await expect(page.getByTestId("ways-line")).toHaveCount(1);
      await page.waitForTimeout(500);
      expect(await tops(page, "hub-item")).toEqual(first);
      expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);

      const open = second.getByTestId("ways-open");
      const box = await open.boundingBox();
      if (vp.name === "phone") expect(Math.min(box!.width, box!.height)).toBeGreaterThanOrEqual(44);
      await open.click();
      await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}`));
    });

    test("the Worklog has one row for both, and a press opens it there", async ({ page }) => {
      await admitted(page);
      await stubWorklog(page);
      const days = week();
      const [garden] = days.projects;
      const end = NOW.getTime() / 1000 - 3600;
      const family = { family: "s-first", way_count: 2 };
      const talk = garden.sessions[0];
      const ways = [
        { ...talk, ...family, session_id: "s-2", display_name: "Reader fonts, way 2", ended_at: end, origin: link },
        { ...talk, ...family, session_id: "s-first", display_name: "Reader fonts", ended_at: end - 60 },
      ];
      const json = { ...days, projects: [{ ...garden, sessions: [...ways, ...garden.sessions] }, ...days.projects.slice(1)] };
      await page.route(/\/api\/changes\?/, (r) => r.fulfill({ json }));
      await page.goto(`${BASE}/sessions`);
      const fam = page.getByTestId("worklog-family-row");
      await expect(fam).toBeVisible({ timeout: 20_000 });
      await expect(fam).toContainText("Reader fonts");
      await expect(fam).toContainText("2 ways");
      await expect(page.locator('[data-testid="worklog-item"][data-session-id="s-2"]')).toHaveCount(0);
      const y = (await fam.boundingBox())!.y;
      if (vp.name === "phone") expect((await fam.boundingBox())!.height).toBeGreaterThanOrEqual(44);
      await fam.click();
      await expect(page.locator('[data-testid="worklog-item"][data-session-id="s-2"]')).toContainText("parts at message 12");
      expect((await fam.boundingBox())!.y).toBeCloseTo(y, 0);
      await fam.click();
      await expect(page.locator('[data-testid="worklog-item"][data-session-id="s-2"]')).toHaveCount(0);
    });
  });
}
