import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { BOX, mockView } from "./fixtures/conv-view-mock";
import { agentOf, agentsAnswer, mockAgents, type AgentsMock } from "./fixtures/agents-mock";
import { READER, READER_SCROLL, openReader } from "./fixtures/reader";

// AGENTSUI on the desktop (1280x800): the Agents line over the prompt of the Conversation view, the list it opens
// and one agent's turns under its row. What only a browser can say: the list leaves the conversation room, scrolls
// by itself, and a poll moves no row. The two routes and the `/view` read are mocked; the page is real. The words,
// the order and the states are pinned in the component tests. CHROMIUM only.

const id = (t: string): string => `[data-testid="${t}"]`;
const row = (page: Page, agent: string) => page.locator(`${id("agent-row")}[data-agent="${agent}"]`);
const SECURITY = "a0000000000000001";
const UI = "a0000000000000002";

async function open(page: Page, list: Parameters<typeof mockAgents>[1]): Promise<AgentsMock> {
  await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX, gridOwner: "local:1", drive: true });
  await mockView(page, 40);
  const mock = await mockAgents(page, list);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await awaitFitSettled(page);
  await openReader(page);
  return mock;
}

test.describe("AGENTSUI desktop 1280x800", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("the line opens a list that leaves the conversation room; an agent's turns open under its row", async ({ page }) => {
    const mock = await open(page, agentsAnswer("workflow-open"));
    await expect(page.locator(id("agents-line"))).toContainText("5 running · 2 finished · 1 stopped on a limit");
    await page.locator(id("agents-line")).click();
    await expect(page.locator(id("agent-row"))).toHaveCount(6);
    const view = (await page.locator(READER).boundingBox())!;
    const panel = (await page.locator(id("agents")).boundingBox())!;
    expect(panel.height).toBeLessThanOrEqual(view.height * 0.6);
    expect((await page.locator(READER_SCROLL).boundingBox())!.height).toBeGreaterThan(100);

    await row(page, SECURITY).locator(id("agent-open")).click();
    await expect(row(page, SECURITY).locator(id("agent-turns"))).toContainText("Find who calls bound_tail.");
    expect(new Set(mock.tails)).toEqual(new Set([SECURITY]));
    await row(page, UI).locator(id("agent-open")).click();
    await expect(page.locator(id("agent-turns"))).toHaveCount(1);
    await expect(row(page, UI).locator(id("agent-turns"))).toBeVisible();

    // A click leaves the keyboard in the terminal: an Esc then is the terminal's, and folds nothing.
    await row(page, UI).locator(id("agent-open")).click();
    await expect(page.locator(id("agent-turns"))).toHaveCount(0);
    expect(await page.evaluate(() => document.activeElement?.closest(".kb-agents, [data-kb-convview]") === null)).toBe(true);
    await page.keyboard.press("Escape");
    await expect(page.locator(id("agents-list"))).toBeVisible();
    await expect(page.locator(READER)).toBeVisible();
    // With the keyboard in the list, Esc folds the list and leaves the view.
    await page.locator(id("agents-line")).focus();
    await page.keyboard.press("Escape");
    await expect(page.locator(id("agents-list"))).toHaveCount(0);
    await expect(page.locator(READER)).toBeVisible();
  });

  test("a poll that brings other words and figures moves no row", async ({ page }) => {
    const mock = await open(page, agentsAnswer("workflow-open"));
    await page.locator(id("agents-line")).click();
    await expect(page.locator(id("agent-row"))).toHaveCount(6);
    const tops = (): Promise<number[]> => page.locator(id("agent-row")).evaluateAll((rows) => rows.map((r) => Math.round(r.getBoundingClientRect().top)));
    const before = await tops();
    const next = agentsAnswer("workflow-open");
    Object.assign(agentOf(next, "judge-ui"), {
      tools: 98,
      last_write_unix: 1_800_000_000,
      pending: { count: 1, name: "Bash", target: `echo ${"a long command ".repeat(12)}`, since_unix: 1_799_999_999 },
    });
    delete agentOf(next, "judge-security").tools;
    mock.list = next;
    await expect(row(page, UI)).toContainText("98 calls", { timeout: 15_000 });
    expect(await tops()).toEqual(before);
  });

  test("a daemon without the route shows nothing", async ({ page }) => {
    const mock = await open(page, null);
    await expect.poll(() => mock.reads).toBeGreaterThan(0);
    await expect(page.locator(id("convview-turn")).first()).toBeVisible();
    await expect(page.locator(".kb-agents")).toHaveCount(0);
  });
});
