import { test, expect, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX, mockView } from "./fixtures/conv-view-mock";
import { agentsAnswer, mockAgents, type AgentsMock } from "./fixtures/agents-mock";
import { PHONE_CONV, openPhoneReader } from "./fixtures/reader";

// AGENTSUI, AGENTVIEW on the phone (360x740, touch): the line over the dock, the Agents tab in the panels sheet, one agent
// in it and larger as a page over it, and Back one step at a time. The agents routes and the `/view` read are mocked;
// the page is real. CHROMIUM only (a real phone is the operator's by-hand pass).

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

  test("line, tab, one agent, open large, and Back one step at a time", async ({ page }) => {
    const mock = await open(page, agentsAnswer("workflow-open"));
    const line = page.locator(id("agents-line"));
    await expect(line).toHaveText("Agents: 5 running · 1 failed · 2 finished");
    expect((await line.boundingBox())!.height).toBeGreaterThanOrEqual(TOUCH);

    await line.tap();
    const sheet = page.locator(id("term-sheet"));
    await expect(page.locator(id("term-sheet-handle"))).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator(".kb-panel__handle-name")).toHaveText("Agents");
    await expect(sheet.locator(id("agent-row"))).toHaveCount(6);
    const tall = async (...what: string[]): Promise<void> => {
      for (const w of what) {
        const all = await heights(page, id(w));
        expect(all.length, w).toBeGreaterThan(0);
        for (const h of all) expect(h, w).toBeGreaterThanOrEqual(TOUCH);
      }
    };
    await tall("agent-open", "agents-finished", "agents-earlier");
    // Nothing is wider than the phone.
    const wide = (el: Element): number => el.scrollWidth - el.clientWidth;
    expect(await sheet.locator(".kb-termshell__panel").evaluate(wide)).toBeLessThanOrEqual(0);

    await sheet.locator(`${id("agent-row")}[data-agent="${SECURITY}"] ${id("agent-open")}`).tap();
    await expect(sheet.locator(id("agent-now-doing"))).toContainText("Running: git grep -n bound_tail");
    await tall("agents-back", "agent-larger", "agent-fold-request", "agent-fold-check", "agent-copy-request", "agent-quote-request");
    expect(await sheet.locator(".kb-termshell__panel").evaluate(wide)).toBeLessThanOrEqual(0);
    expect(mock.tails).toEqual([]);

    await sheet.locator(id("agent-larger")).tap();
    const agent = page.locator("#kb-agent-sheet");
    await expect(agent.locator(id("agent-glance"))).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`\\?agent=${TERM_ID}/`));
    await agent.locator(id("agent-side-turns")).tap();
    await expect(agent.locator(id("agent-turns"))).toContainText("Find who calls bound_tail.");
    await expect(agent.locator("textarea, input")).toHaveCount(0);
    expect((await agent.locator(id("agent-back")).boundingBox())!.height).toBeGreaterThanOrEqual(TOUCH);
    expect(new Set(mock.tails)).toEqual(new Set([SECURITY]));

    await back(page);
    await expect(agent).toHaveCount(0);
    await expect(sheet.locator(id("agent-glance"))).toBeVisible();
    await back(page);
    await expect(sheet.locator(id("agents-list"))).toBeVisible();
    await back(page);
    await expect(page.locator(id("term-sheet"))).toHaveAttribute("data-open", "0");
    await expect(page.locator(PHONE_CONV)).toBeVisible();
    await back(page);
    await expect(page.locator(PHONE_CONV)).toHaveCount(0);
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
  });

  test("a daemon without the route shows nothing in the conversation", async ({ page }) => {
    const mock = await open(page, null);
    await expect.poll(() => mock.reads).toBeGreaterThan(0);
    await expect(page.locator(".kb-agents")).toHaveCount(0);
  });
});
