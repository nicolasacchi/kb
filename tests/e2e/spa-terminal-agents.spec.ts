import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { BOX, mockView } from "./fixtures/conv-view-mock";
import { aboutAtWork, agentOf, agentsAnswer, mockAgents, type AgentsMock } from "./fixtures/agents-mock";
import { READER, openReader, seedReaderMode } from "./fixtures/reader";

// AGENTSUI, AGENTVIEW on the desktop (1280x800): the one line in the Conversation view, the Agents tab it opens, and one
// agent in it. What only a browser can say: the keyboard goes along, a poll moves no row, and nothing scrolls
// sideways. The agents routes and the `/view` read are mocked; the page is real. The words, the order and the states
// are pinned in the component tests. CHROMIUM only.

const id = (t: string): string => `[data-testid="${t}"]`;
const row = (page: Page, agent: string) => page.locator(`${id("agent-row")}[data-agent="${agent}"]`);
const SECURITY = "a0000000000000001";
const UI = "a0000000000000002";
const TAB = id("agents-tab");
/** What has the keyboard, by its test id. */
const focused = (page: Page): Promise<string> => page.evaluate(() => document.activeElement?.getAttribute("data-testid") ?? "");
const sideways = (page: Page): Promise<number> => page.locator(".kb-termshell__panel").evaluate((e) => e.scrollWidth - e.clientWidth);

async function open(page: Page, list: Parameters<typeof mockAgents>[1]): Promise<AgentsMock> {
  // Full screen the panels are not beside it.
  await seedReaderMode(page, "pane");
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

  test("the line opens the tab, a row its agent, a group its steps; Esc goes back one step at a time", async ({ page }) => {
    const mock = await open(page, agentsAnswer("workflow-open"));
    const line = page.locator(`${READER} ${id("agents-line")}`);
    await expect(line).toHaveText("Agents: 5 running · 1 failed · 2 finished");
    await line.click();
    await expect(page.locator(id("term-tab-agents"))).toHaveAttribute("aria-selected", "true");
    await expect(page.locator(id("term-tab-agents"))).toHaveAccessibleName("Agents, 5 running");
    await expect(page.locator(`${TAB} ${id("agent-row")}`)).toHaveCount(6);
    // The conversation is still there, and has no list of its own.
    await expect(page.locator(READER)).toBeVisible();
    await expect(page.locator(id("agents-list"))).toHaveCount(1);
    expect(await sideways(page)).toBeLessThanOrEqual(0);

    await row(page, SECURITY).locator(id("agent-open")).click();
    await expect(page.locator(`${TAB} ${id("agent-now-doing")}`)).toContainText("Running: git grep -n bound_tail");
    await expect(page.locator(id("agents-list"))).toHaveCount(0);
    expect(await focused(page)).toBe("agents-back");
    expect(new Set(mock.abouts)).toEqual(new Set([SECURITY]));
    // None of its turns: they are asked for in the large view, on a press.
    expect(mock.tails).toEqual([]);

    await page.locator(id("agent-fold-check")).click();
    await expect(page.locator(id("agent-step"))).toHaveCount(2);
    await expect(page.locator(id("agent-step")).first()).toContainText("failed: Exit code 101");
    expect(new Set(mock.steps)).toEqual(new Set(["check"]));
    expect(await sideways(page)).toBeLessThanOrEqual(0);

    await page.keyboard.press("Escape");
    await expect(page.locator(id("agent-glance"))).toHaveCount(0);
    await expect(row(page, SECURITY).locator(id("agent-open"))).toBeFocused();
    await expect(page.locator(READER)).toBeVisible();
    // It is as it was left when it is opened again.
    await page.keyboard.press("Enter");
    await expect(page.locator(id("agent-fold-check"))).toHaveAttribute("aria-expanded", "true");
  });

  test("a poll that brings other words and figures moves no row, and nothing in an open agent", async ({ page }) => {
    const mock = await open(page, agentsAnswer("workflow-open"));
    await page.locator(id("term-tab-agents")).click();
    await expect(page.locator(id("agent-row"))).toHaveCount(6);
    const tops = (what: string): Promise<number[]> => page.locator(id(what)).evaluateAll((rows) => rows.map((r) => Math.round(r.getBoundingClientRect().top)));
    const before = await tops("agent-row");
    const long = `echo ${"a long command ".repeat(12)}`;
    const next = agentsAnswer("workflow-open");
    Object.assign(agentOf(next, "judge-ui"), { last_write_unix: 1_800_000_000, pending: { count: 1, name: "Bash", target: long, since_unix: 1_799_999_999 } });
    delete agentOf(next, "judge-security").pending;
    mock.list = next;
    await expect(row(page, UI)).toContainText("Running: echo a long command", { timeout: 15_000 });
    expect(await tops("agent-row")).toEqual(before);
    expect(await sideways(page)).toBeLessThanOrEqual(0);

    mock.about = () => aboutAtWork({ words: undefined });
    await row(page, UI).locator(id("agent-open")).click();
    await expect(page.locator(id("agent-now"))).toBeVisible();
    const quiet = await tops("agent-quiet");
    mock.about = () => aboutAtWork({ rev: "91-1-0", words: { text: "What it says is much longer now. ".repeat(20) } });
    await expect(page.locator(id("agent-now-said"))).toContainText("It said: What it says", { timeout: 15_000 });
    expect(await tops("agent-quiet")).toEqual(quiet);
  });

  test("another tab and back: the agent is still open", async ({ page }) => {
    await open(page, agentsAnswer("workflow-completed"));
    await page.locator(id("term-tab-agents")).click();
    // Nothing runs: no count.
    await expect(page.locator(id("term-tab-agents"))).toHaveAccessibleName("Agents");
    await page.locator(id("agent-open")).first().click();
    await expect(page.locator(id("agent-trouble"))).toContainText("You have hit your weekly limit.");
    await page.locator(id("term-tab-files")).click();
    await page.locator(id("term-tab-agents")).click();
    await expect(page.locator(id("agent-trouble"))).toBeVisible();
    await page.locator(id("agents-back")).click();
    await expect(page.locator(id("agents-list"))).toBeVisible();
  });

  test("a daemon without the route: no line in the conversation, and the tab says so in one sentence", async ({ page }) => {
    const mock = await open(page, null);
    await expect.poll(() => mock.reads).toBeGreaterThan(0);
    await expect(page.locator(id("convview-turn")).first()).toBeVisible();
    await expect(page.locator(`${READER} .kb-agents`)).toHaveCount(0);
    await page.locator(id("term-tab-agents")).click();
    await expect(page.locator(id("agents-why"))).toHaveText("The agents cannot be read now.");
  });

  test("a daemon without the page of one agent: how it stands, and the way to its turns", async ({ page }) => {
    const mock = await open(page, agentsAnswer("workflow-open"));
    mock.about = null;
    await page.locator(id("term-tab-agents")).click();
    await row(page, SECURITY).locator(id("agent-open")).click();
    await expect(page.locator(id("agent-no-summary"))).toHaveText("Its summary is not available. Open large shows all it said and did.");
    await expect(page.locator(id("agent-larger"))).toBeVisible();
  });
});
