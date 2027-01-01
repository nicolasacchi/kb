import { test, expect, type BrowserContext, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// NOTIFYWIRE - with the tab hidden, a terminal that needs the operator or
// finishes puts a count in the document title (no sound, no notification), and
// opening that terminal clears it. Both terminals and the live-status rows are
// synthetic route mocks; CHROMIUM desktop only.

const OTHER = "t-other";
const OTHER_SID = "spec-notify-other";
/** The live-status poll of the page (`POLL_MS` in web/src/hooks/useLiveSessions.ts). */
const LIVE_POLL_MS = 10_000;

/** `since`: since when it is in that state; absent: long ago. */
type Fx = { blocked: boolean; state: string; since?: number };

async function admit(page: Page | BrowserContext): Promise<void> {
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

const liveRow = (sid: string, state: string, blocked: boolean, since = 1760000000) => ({
  session_id: sid,
  harness: "claude",
  holder: "agent",
  state,
  source: "hook",
  confidence: "observed",
  since_unix: since,
  since_secs: 10,
  resume: "",
  blocked,
});

test.describe("NOTIFYWIRE hidden-tab title", () => {
  test("a hidden tab shows the count for a blocked terminal and, from a count-free baseline, for a finished one; opening clears it", async ({ page }) => {
    const fx: Fx = { blocked: false, state: "working" };
    const polls = { n: 0 };
    await page.clock.install();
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
    await page.route("**/api/sessions/live-status", (route) => {
      polls.n += 1;
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          sessions: [liveRow(SID, "working", false), liveRow(OTHER_SID, fx.state, fx.blocked, fx.since)],
        }),
      });
    });
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator(`[data-testid="hub-row"][data-term="${OTHER}"]`)).toBeVisible({ timeout: 20_000 });
    const before = await page.evaluate(() => document.title);
    expect(before).not.toMatch(/^\(/);
    const title = () => page.evaluate(() => document.title);
    const setHidden = (hidden: boolean) =>
      page.evaluate((h) => {
        Object.defineProperty(document, "hidden", { configurable: true, get: () => h });
        document.dispatchEvent(new Event("visibilitychange"));
      }, hidden);
    const row = page.locator(`[data-testid="hub-row"][data-term="${OTHER}"]`);
    // One tick of the page's own poll timer: the clock jumps the interval, the page sends the
    // request, and this returns once the page has the answer. A jump that lands while a read is
    // still settling sends nothing; the timeout leaves room for the next natural poll.
    const nextPoll = async () => {
      const answered = page.waitForResponse("**/api/sessions/live-status", { timeout: 20_000 });
      await page.clock.fastForward(LIVE_POLL_MS);
      await (await answered).finished();
    };

    // 1. Blocked while hidden: the count appears.
    await setHidden(true);
    fx.blocked = true;
    await nextPoll();
    await expect.poll(title, { timeout: 30_000 }).toMatch(/^\(1\) /);

    // 2. The operator comes back and opens the terminal: no count. Unblocking without
    //    finishing (state stays "working") must leave the title count-free, so a
    //    stale "(1)" from step 1 can never satisfy a later assertion.
    fx.blocked = false;
    await setHidden(false);
    await row.click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${OTHER}$`));
    await nextPoll();
    await expect.poll(title, { timeout: 15_000 }).not.toMatch(/^\(/);
    await page.goBack();
    await expect(row).toBeVisible({ timeout: 20_000 });

    // 3. Negative control: hidden, several polls, nothing finishes: still no count.
    //    A count stays until its terminal is opened, so one set by any of the polls
    //    is still there after the second of real time that lets the last one render.
    await setHidden(true);
    const seen = polls.n;
    for (let i = 0; i < 3; i += 1) await nextPoll();
    await expect.poll(() => polls.n, { timeout: 45_000 }).toBeGreaterThanOrEqual(seen + 3);
    await page.waitForTimeout(1_000);
    expect(await title()).not.toMatch(/^\(/);

    // 4. Now it finishes in the background (turn ended, unblocked): the count is back,
    //    observed from a count-free baseline, so only the finished-unseen path can set it.
    //    It ended now, by the page's clock: a turn that ended before the visit of step 2
    //    was looked at there, if that visit was long enough to count, and has no count.
    fx.since = await page.evaluate(() => Math.ceil(Date.now() / 1000));
    fx.state = "waiting";
    await nextPoll();
    await expect.poll(title, { timeout: 30_000 }).toMatch(/^\(1\) /);

    // 5. Opening that terminal clears it.
    await setHidden(false);
    await row.click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${OTHER}$`));
    await expect.poll(title, { timeout: 15_000 }).not.toMatch(/^\(/);
  });
});

// AWAYNOTE - two windows of kb, each with real Web Locks and a stand-in for the system's notifications and for the
// focus (the browser under test says that every page has it).
test.describe("AWAYNOTE two windows", () => {
  test("a question is one notification, from the window that shows the terminal, and none while one of them has the focus", async ({
    page,
    context,
  }) => {
    const fx: Fx = { blocked: false, state: "working" };
    await context.addInitScript(() => {
      // Not a frame, and not the empty page a window begins with: neither has a storage.
      if (window.top !== window || !location.protocol.startsWith("http")) return;
      const w = window as unknown as { __focus: boolean; __made: string[]; Notification: unknown };
      w.__focus = false;
      w.__made = [];
      document.hasFocus = () => w.__focus;
      w.Notification = class {
        static permission = "granted";
        onclick: unknown = null;
        constructor(_title: string, opts: { body: string }) {
          w.__made.push(opts.body);
        }
        close(): void {}
      };
      localStorage.setItem("kb-term-notify", "1");
    });
    await admit(context);
    await context.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms: [termRow(OTHER, OTHER_SID)] }) });
    });
    await context.route("**/api/sessions/live-status", (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ sessions: [{ ...liveRow(OTHER_SID, fx.state, fx.blocked), title: "Synthetic task" }] }),
      }),
    );
    const other = await context.newPage();
    // The one opened first would speak if both were alike.
    await other.goto(`${BASE}/settings`);
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator(`[data-testid="hub-row"][data-term="${OTHER}"]`)).toBeVisible({ timeout: 20_000 });
    const here = () =>
      page.evaluate(async () => {
        const { held } = await navigator.locks.query();
        const names = (held ?? []).map((l) => l.name ?? "").filter((n) => n.startsWith("kb-page:"));
        return names.map((n) => (JSON.parse(n.slice("kb-page:".length)) as { here: boolean }).here).sort();
      });
    await expect.poll(here, { timeout: 20_000 }).toEqual([false, false]);
    const made = (p: Page) => p.evaluate(() => (window as unknown as { __made: string[] }).__made);
    /** Both windows read the rows again, as they do when one comes to the front, and have drawn the answer. */
    const read = async (asks: boolean) => {
      fx.blocked = asks;
      // Two returns within 300 ms are one read (`SAME_RETURN_MS` in web/src/hooks/useLiveSessions.ts).
      await page.waitForTimeout(400);
      for (const p of [other, page]) {
        await p.evaluate(() => window.dispatchEvent(new Event("focus")));
        await expect.poll(() => p.title(), { timeout: 20_000 }).toMatch(asks ? /^\(1\) / : /^[^(]/);
      }
    };

    await read(true);
    await expect.poll(() => made(page)).toHaveLength(1);
    expect((await made(page))[0]).toMatch(/^Synthetic task \(.+\) needs you$/);
    expect(await made(other)).toEqual([]);

    // He goes to the other window: a toast is there, and no window raises anything.
    await read(false);
    await other.evaluate(() => {
      (window as unknown as { __focus: boolean }).__focus = true;
      window.dispatchEvent(new Event("focus"));
    });
    await expect.poll(here).toEqual([false, true]);
    await read(true);
    await expect(other.getByText(/^Synthetic task \(.+\) needs you$/).first()).toBeVisible();
    await page.waitForTimeout(500);
    expect(await made(page)).toHaveLength(1);
    expect(await made(other)).toEqual([]);

    // Each window is about a project now, and he is in the one that is about another: the toast is in the terminal's
    // own window, and his says who waits elsewhere. No window raises anything.
    await read(false);
    await page.goto(`${BASE}/terminals?project=synthetic`);
    await other.goto(`${BASE}/terminals?project=beta`);
    await other.evaluate(() => {
      (window as unknown as { __focus: boolean }).__focus = true;
      window.dispatchEvent(new Event("focus"));
    });
    await expect.poll(here, { timeout: 20_000 }).toEqual([false, true]);
    fx.blocked = true;
    await page.waitForTimeout(400);
    for (const p of [other, page]) await p.evaluate(() => window.dispatchEvent(new Event("focus")));
    await expect(page.getByText(/^Synthetic task \(.+\) needs you$/).first()).toBeVisible({ timeout: 20_000 });
    await expect(other.getByTestId("elsewhere-line")).toHaveText(/Elsewhere: 1 needs you/, { timeout: 20_000 });
    await page.waitForTimeout(500);
    await expect(other.locator("[data-kb-toast]")).toHaveCount(0);
    expect([...(await made(page)), ...(await made(other))]).toEqual([]);
    await context.unrouteAll({ behavior: "ignoreErrors" });
    await other.close();
  });
});
