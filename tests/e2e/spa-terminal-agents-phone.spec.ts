import { test, expect, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX, mockView } from "./fixtures/conv-view-mock";
import { agentsAnswer, mockAgents, type AgentsMock } from "./fixtures/agents-mock";
import { PHONE_CONV, openPhoneReader } from "./fixtures/reader";

// AGENTSUI on the phone (360x740, touch): the line over the dock, the list as a sheet, one agent as a page over it,
// and Back one step at a time. The two routes and the `/view` read are mocked; the page is real. CHROMIUM only (a
// real phone is the operator's by-hand pass).

const id = (t: string): string => `[data-testid="${t}"]`;
const SECURITY = "a0000000000000001";
const TOUCH = 44;

async function open(page: Page, list: Parameters<typeof mockAgents>[1]): Promise<AgentsMock> {
  await installCloseWatcherStub(page);
  await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX, drive: true, viewer: "ws-e2eviewer01" });
  await mockView(page, 24);
  const mock = await mockAgents(page, list);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator("[data-kb-term-viewport]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await openPhoneReader(page);
  return mock;
}

/** Android Back: the platform closes the newest layer that watches for it. */
const back = (page: Page): Promise<void> =>
  page.evaluate(() => {
    const cw = (window as unknown as { __cw: { instances: Array<{ alive: boolean; requestClose(): void }> } }).__cw;
    [...cw.instances].reverse().find((w) => w.alive)?.requestClose();
  });

/** The height of every element of `sel` that is on screen. */
const heights = (page: Page, sel: string): Promise<number[]> =>
  page.locator(sel).evaluateAll((els) => els.map((e) => e.getBoundingClientRect().height).filter((h) => h > 0));

test.describe("AGENTSUI phone 360x740", () => {
  test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });

  test("line, list, one agent, and Back one step at a time", async ({ page }) => {
    const mock = await open(page, agentsAnswer("workflow-open"));
    const line = page.locator(id("agents-line"));
    await expect(line).toContainText("5 running · 2 done · 1 on a limit");
    expect((await line.boundingBox())!.height).toBeGreaterThanOrEqual(TOUCH);

    await line.tap();
    const sheet = page.locator("#kb-agents-sheet");
    await expect(sheet.locator(id("agent-row"))).toHaveCount(6);
    for (const what of ["agent-open", "agents-finished", "agents-earlier", "agents-close"]) {
      const all = await heights(page, `#kb-agents-sheet ${id(what)}`);
      expect(all.length, what).toBeGreaterThan(0);
      for (const h of all) expect(h, what).toBeGreaterThanOrEqual(TOUCH);
    }
    // Nothing is wider than the phone.
    expect(await sheet.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);

    await sheet.locator(`${id("agent-row")}[data-agent="${SECURITY}"] ${id("agent-open")}`).tap();
    const agent = page.locator("#kb-agent-sheet");
    await expect(agent.locator(id("agent-turns"))).toContainText("Find who calls bound_tail.");
    await expect(agent.locator(id("agent-page-facts"))).toContainText("git grep -n bound_tail");
    await expect(agent.locator("textarea, input")).toHaveCount(0);
    expect((await agent.locator(id("agent-back")).boundingBox())!.height).toBeGreaterThanOrEqual(TOUCH);
    expect(new Set(mock.tails)).toEqual(new Set([SECURITY]));

    await back(page);
    await expect(agent).toHaveCount(0);
    await expect(sheet).toBeVisible();
    await back(page);
    await expect(sheet).toHaveCount(0);
    await expect(page.locator(PHONE_CONV)).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}`));
  });

  test("a daemon without the route shows nothing", async ({ page }) => {
    const mock = await open(page, null);
    await expect.poll(() => mock.reads).toBeGreaterThan(0);
    await expect(page.locator(".kb-agents")).toHaveCount(0);
  });
});
