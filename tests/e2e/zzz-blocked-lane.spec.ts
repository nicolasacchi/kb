import { test, expect, type APIRequestContext, type Page } from "./test";
import { BASE } from "./helpers";

// What runs outside kb, and what of it waits for you. Beats go straight to the daemon (the hook's own wire shape). A
// caller without terminals, as this daemon has them off, finds the list at the top of the Worklog; a caller with
// terminals finds it on the Terminals page. Both see the same blocked session: what asks first, in the daemon's
// words, and it leaves WITHOUT a reload when it is answered (session.state SSE edge; the poll is 10 s).
//
// Named `zzz-` so it runs after every visual spec (files run alphabetically, one worker): it adds live sessions the
// other specs never expect. Assertions name this file's own sessions, never the whole list.
const STAMP = Date.now();
const PROJECT = `e2e-live-${STAMP}`;
const BLOCKED = `e2e-blocked-${STAMP}`;
const WORKING = [0, 1, 2, 3, 4, 5].map((n) => `e2e-working-${n}-${STAMP}`);

async function beat(request: APIRequestContext, sid: string, event: string, detail?: object) {
  const r = await request.post(`${BASE}/api/sessions/beat`, {
    data: {
      v: 1,
      session_id: sid,
      harness: "claude",
      event,
      at: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
      cwd: `/work/${PROJECT}`,
      ...(detail ? { detail } : {}),
    },
  });
  expect(r.status(), `beat ${event}`).toBe(200);
}

const ask = (summary: string) => ({ reason: "needs input", request: { kind: "permission", tool: "Bash", summary } });

/** Everything the page sends to the sessions and terminals that is not a read. */
function writesOf(page: Page): string[] {
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() !== "GET" && /\/api\/(sessions|terms)/.test(r.url())) writes.push(`${r.method()} ${r.url()}`);
  });
  return writes;
}

const rowOf = (page: Page, sid: string) => page.locator(`[data-testid="elsewhere-row"][data-session="${sid}"]`);

/** The list shows five and has the rest behind "N more". */
async function showAll(page: Page): Promise<void> {
  const more = page.getByTestId("hub-elsewhere-more");
  if ((await more.count()) > 0) await more.click();
}

/** This browser is one with terminals, none of them open. The daemon has them off, so it says no place: the test does. */
async function withTerminals(page: Page): Promise<void> {
  await page.route("**/api/identity*", async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, json: { ...((await res.json()) as object), terminal_admitted: true } });
  });
  await page.route("**/api/terms", (route) =>
    route.request().method() === "GET" ? route.fulfill({ json: { terms: [] } }) : route.continue(),
  );
  await page.route("**/api/sessions/live-status", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as { sessions: { state: string }[] };
    const runs = (s: { state: string }) => ["working", "stalled", "waiting"].includes(s.state);
    const sessions = j.sessions.map((s) => (runs(s) ? { ...s, place: "outside" } : s));
    await route.fulfill({ response: res, json: { ...j, sessions } });
  });
}

test.describe("a session outside kb that waits for you", () => {
  test.beforeAll(async ({ request }) => {
    for (const sid of WORKING) await beat(request, sid, "start");
    await beat(request, BLOCKED, "start");
  });
  test.beforeEach(async ({ request }) => {
    await beat(request, BLOCKED, "blocked", ask(`npm run build ${STAMP}`));
  });
  test.afterAll(async ({ request }) => {
    for (const sid of [BLOCKED, ...WORKING]) await beat(request, sid, "end");
  });

  test("without terminals: it is first on the Worklog, a heartbeat keeps it, and the answer clears it", async ({ page, request }) => {
    const writes = writesOf(page);
    await page.goto(`${BASE}/sessions`);
    const list = page.locator("#running-elsewhere");
    await expect(list).toBeVisible();
    await expect(list).toHaveAttribute("open", "");
    const row = rowOf(page, BLOCKED);
    await expect(row).toHaveAttribute("data-run", "needs");
    await expect(row).toContainText(`npm run build ${STAMP}`);
    await expect(row).toContainText(PROJECT);
    await expect(row).toHaveAttribute("href", `/sessions/${BLOCKED}`);
    // Who asks stands before who works.
    await expect(list.getByTestId("elsewhere-row").first()).toHaveAttribute("data-run", "needs");

    const chip = page.getByTestId("header-waiting");
    await expect(chip).toHaveAttribute("data-kb-blocked", "");
    await expect(chip).toContainText(/\d+ blocked/);
    await expect(chip).toHaveAttribute("href", /#running-elsewhere$/);

    // The question that comes next takes the place of the first.
    await beat(request, BLOCKED, "blocked", ask(`npm run clean ${STAMP}`));
    await expect(row).toContainText(`npm run clean ${STAMP}`, { timeout: 20_000 });

    // A tool heartbeat keeps the block, even across a reload.
    await beat(request, BLOCKED, "tool");
    await page.reload();
    await expect(row).toHaveAttribute("data-run", "needs");

    await beat(request, BLOCKED, "unblocked");
    await expect(page.locator(`[data-testid="elsewhere-row"][data-session="${BLOCKED}"][data-run="needs"]`)).toHaveCount(0, {
      timeout: 5_000,
    });
    // The list stays open under a reader: only the mark went.
    await expect(list).toHaveAttribute("open", "");
    expect(writes, "the page must send no write of its own").toEqual([]);
  });

  test("with terminals: it is on the Terminals page, and the Worklog has a line that leads there and no list", async ({ page, request }) => {
    const writes = writesOf(page);
    await withTerminals(page);
    await page.goto(`${BASE}/terminals`);
    const list = page.getByTestId("hub-elsewhere");
    // A question opens the list by itself.
    await expect(list).toHaveAttribute("open", "", { timeout: 20_000 });
    const row = rowOf(page, BLOCKED);
    await expect(row).toHaveAttribute("data-run", "needs");
    await expect(row).toContainText(`npm run build ${STAMP}`);

    await page.goto(`${BASE}/sessions`);
    const line = page.getByTestId("worklog-now");
    await expect(line).toHaveText(/^\d+ running now, \d+ needs? you$/, { timeout: 20_000 });
    await expect(page.locator("#running-elsewhere")).toHaveCount(0);
    await expect(page.getByTestId("worklog-boards")).toHaveCount(0);
    await line.click();
    await expect(page).toHaveURL(/\/terminals$/);
    await expect(row).toHaveAttribute("data-run", "needs");

    await beat(request, BLOCKED, "unblocked");
    await expect(page.locator(`[data-testid="elsewhere-row"][data-session="${BLOCKED}"][data-run="needs"]`)).toHaveCount(0, {
      timeout: 15_000,
    });
    expect(writes, "the page must send no write of its own").toEqual([]);
  });

  test("on a phone the page scrolls, not the list, and every target is 44 px", async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true });
    const page = await ctx.newPage();
    try {
      await page.goto(`${BASE}/sessions`);
      const list = page.locator("#running-elsewhere");
      await expect(list).toBeVisible();
      await showAll(page);
      for (const sid of [BLOCKED, ...WORKING]) await expect(rowOf(page, sid)).toBeAttached();
      const m = await page.evaluate(() => {
        const list = document.querySelector("#running-elsewhere") as HTMLElement;
        const inner = [list, ...list.querySelectorAll<HTMLElement>("*")].filter((e) => /auto|scroll/.test(getComputedStyle(e).overflowY));
        const root = document.scrollingElement as HTMLElement;
        return { inner: inner.length, sideways: root.scrollWidth - root.clientWidth };
      });
      expect(m.inner, "nothing in the list scrolls on its own").toBe(0);
      expect(m.sideways).toBeLessThanOrEqual(0);
      for (const target of [list.locator("summary"), rowOf(page, BLOCKED), rowOf(page, WORKING[5])]) {
        // Centred between the bar at the top and the one at the bottom, where a person can tap it.
        await target.evaluate((el) => el.scrollIntoView({ block: "center" }));
        const box = await target.boundingBox();
        expect(box?.height ?? 0).toBeGreaterThanOrEqual(43.5);
        expect(box!.y).toBeGreaterThanOrEqual(44);
        expect(box!.y + box!.height).toBeLessThanOrEqual(844 - 48);
      }
    } finally {
      await ctx.close();
    }
  });
});
