import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX, mockView } from "./fixtures/convview-phone";
import { READER } from "./fixtures/reader";

// A page load at a terminal's own address asks for what it needs side by side, and for nothing twice. The list,
// the ticket and the stream are the fake tap's (SYNTHETIC content); the page and its code are real.

interface Stats {
  listReads: number;
  tickets: number;
  sockets: number;
}

const LINK = `${BASE}/terminals/${TERM_ID}`;
const LIVE = '[data-kb-term][data-kb-term-phase="live"]';
const TERMINAL_CODE = /\/assets\/TerminalPanel\.lazy-[^/]+\.js$/;
const LIST = /\/api\/terms$/;
const TICKET = /\/api\/terms\/[^/]+\/ticket$/;
const CONVERSATION_CODE = /\/assets\/ConvPanel-[^/]+\.js$/;

/** The page's own code comes only after `release`; `urls` is every request so far, `asked(re)` whether one matches. */
async function holdTheRoute(page: Page): Promise<{ urls: readonly string[]; asked: (file: RegExp) => boolean; release: () => void }> {
  const urls: string[] = [];
  page.on("request", (r) => urls.push(r.url()));
  let release = (): void => undefined;
  const gate = new Promise<void>((r) => (release = r));
  await page.route(/\/assets\/termPage-[^/]+\.js$/, async (route) => {
    await gate;
    await route.continue();
  });
  return { urls, asked: (file) => urls.some((u) => file.test(u)), release: () => release() };
}

test("the terminal's code and the list do not wait for the page's code; one list read before the one ticket, one socket", async ({ page }) => {
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 300 })) as unknown as Stats;
  const route = await holdTheRoute(page);
  await page.goto(LINK, { waitUntil: "commit" });
  await expect.poll(() => route.asked(TERMINAL_CODE), { message: "the terminal's code", timeout: 15_000 }).toBe(true);
  await expect.poll(() => stats.listReads, { message: "the list" }).toBe(1);
  expect(stats.tickets, "whether there is a terminal is not known yet").toBe(0);

  route.release();
  await expect(page.locator(LIVE)).toBeVisible({ timeout: 30_000 });
  await page.waitForTimeout(500);
  expect({ tickets: stats.tickets, sockets: stats.sockets }).toEqual({ tickets: 1, sockets: 1 });
  // The page joins the early read. A read after that is another matter: a terminal that is live asks who holds its
  // grid before it follows the window (GridControls).
  const before = route.urls.slice(0, route.urls.findIndex((u) => TICKET.test(u)));
  expect(before.filter((u) => LIST.test(u)), "list reads before the ticket").toHaveLength(1);
});

test("a terminal that opens as its conversation loads that code only, and asks for no ticket and no socket", async ({ page }) => {
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "omp", tailText: BOX, drive: true })) as unknown as Stats;
  await mockView(page, 24);
  await page.addInitScript(() => window.localStorage.setItem("kb.term.openAs", "conversation"));
  const route = await holdTheRoute(page);
  await page.goto(LINK, { waitUntil: "commit" });
  await expect.poll(() => route.asked(CONVERSATION_CODE), { message: "the conversation's code", timeout: 15_000 }).toBe(true);
  await expect.poll(() => stats.listReads, { message: "the list" }).toBe(1);
  expect(route.asked(TERMINAL_CODE), "the terminal's code waits until the conversation is there").toBe(false);

  route.release();
  await expect(page.locator(READER)).toContainText("synthetic answer 23", { timeout: 30_000 });
  expect({ lists: stats.listReads, tickets: stats.tickets, sockets: stats.sockets }).toEqual({ lists: 1, tickets: 0, sockets: 0 });
});
