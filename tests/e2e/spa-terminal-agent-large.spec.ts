import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { BOX, mockView } from "./fixtures/conv-view-mock";
import { agentsAnswer, mockAgents, type AgentsMock } from "./fixtures/agents-mock";
import { READER, openReader, recordGridCalls, seedReaderMode, termScroll, wheelOverTerm } from "./fixtures/reader";

// AGENTLARGE on the desktop (1440x900): an agent over the terminal's pane. What only a browser can say: it fills the
// pane, the terminal under it keeps its size, its connection and its scroll place, and the browser's own Back, reload
// and new tab work on it. The agents routes and the `/view` read are mocked; the page is real. The words, the
// order and the phone's page are pinned in the component tests. CHROMIUM only.

const id = (t: string): string => `[data-testid="${t}"]`;
const LARGE = id("agent-large");
const PANE = ".kb-term__pane";
const TAB = id("agents-tab");
const RUN = "wf_00000001-aaa";
const SECURITY = "a0000000000000001";
const UI = "a0000000000000002";
const row = (agent: string): string => `${TAB} ${id("agent-row")}[data-agent="${agent}"] ${id("agent-open")}`;
/** Its row in the Agents tab, then "Open large" on its page there. */
async function openLarge(page: Page, agent: string): Promise<void> {
  await page.locator(row(agent)).click();
  await page.locator(`${TAB} ${id("agent-larger")}`).click();
}
const allTurns = (page: Page): Promise<void> => page.locator(`${LARGE} ${id("agent-side-turns")}`).click();
const address = (agent: string): RegExp => new RegExp(`/terminals/${TERM_ID}\\?agent=${TERM_ID}/${RUN}/${agent}$`);

interface Open {
  agents: AgentsMock;
  tap: { sockets: number };
  grid: string[];
}

async function open(page: Page): Promise<Open> {
  await seedReaderMode(page, "pane");
  const tap = (await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX, gridOwner: "local:1", drive: true })) as { sockets: number };
  await mockView(page, 40);
  const agents = await mockAgents(page, agentsAnswer("workflow-open"));
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await awaitFitSettled(page);
  return { agents, tap, grid: recordGridCalls(page) };
}

/** The size of the terminal's screen, its grid and its text. */
const shape = (page: Page): Promise<unknown> =>
  page.evaluate(() => {
    const host = document.querySelector("[data-kb-term]") as unknown as HTMLElement & { __kbTerm: { cols: number; rows: number; options: { fontSize?: number } } };
    const box = host.querySelector(".xterm-screen")!.getBoundingClientRect();
    return { w: Math.round(box.width), h: Math.round(box.height), cols: host.__kbTerm.cols, rows: host.__kbTerm.rows, font: host.__kbTerm.options.fontSize };
  });

test.describe("AGENTLARGE desktop 1440x900", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("from the Agents tab: fills the pane, the list beside it switches it, and the terminal comes back as it was", async ({ page }) => {
    const { agents, tap, grid } = await open(page);
    await page.locator(id("term-tab-agents")).click();
    await expect(page.locator(`${TAB} ${id("agent-row")}`)).toHaveCount(6);
    await wheelOverTerm(page, -120, 4);
    await awaitFitSettled(page);
    const scroll = await termScroll(page);
    expect(scroll.y).toBeLessThan(scroll.base);
    const before = await shape(page);
    const sockets = tap.sockets;
    grid.length = 0;

    await openLarge(page, SECURITY);
    await expect(page).toHaveURL(address(SECURITY));
    await expect(page.locator(`${LARGE} ${id("agent-asked-first")}`)).toContainText("Check the wire of the new route");
    await expect(page.locator(LARGE)).toBeFocused();
    // The tab has its list again, with this one marked; the turns are read when they are asked for.
    await expect(page.locator(id("agent-glance"))).toHaveCount(1);
    await expect(page.locator(row(SECURITY))).toHaveAttribute("aria-current", "true");
    expect(agents.tails).toEqual([]);
    const view = (await page.locator(LARGE).boundingBox())!;
    const pane = (await page.locator(PANE).boundingBox())!;
    for (const k of ["x", "y", "width", "height"] as const) expect(Math.abs(view[k] - pane[k]), k).toBeLessThanOrEqual(1);
    expect(await shape(page)).toEqual(before);

    await allTurns(page);
    await expect(page.locator(LARGE)).toContainText("Find who calls bound_tail.");
    await page.locator(row(UI)).click();
    await expect(page.locator(id("agent-large-name"))).toHaveText("judge-ui");
    await expect(page).toHaveURL(address(UI));
    await expect(page.locator(id("agent-turns"))).toHaveCount(1);
    expect(new Set(agents.tails)).toEqual(new Set([SECURITY, UI]));

    // One Back closes it, however many agents were looked at. The keyboard stays on the row that was pressed last.
    await page.goBack();
    await expect(page.locator(LARGE)).toHaveCount(0);
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await expect(page.locator(row(UI))).toBeFocused();
    expect(await shape(page)).toEqual(before);
    expect(await termScroll(page)).toEqual(scroll);
    expect(tap.sockets).toBe(sockets);
    expect(grid).toEqual([]);
  });

  test("from the Conversation view: over it, a reload shows it again, and Escape goes back", async ({ page }) => {
    await open(page);
    await openReader(page);
    await page.locator(`${READER} ${id("agents-line")}`).click();
    await openLarge(page, SECURITY);
    await expect(page.locator(LARGE)).toContainText("Check the wire of the new route");
    await page.keyboard.press("Escape");
    await expect(page.locator(LARGE)).toHaveCount(0);
    await expect(page.locator(READER)).toBeVisible();
    await expect(page.locator(row(SECURITY))).toBeFocused();

    await openLarge(page, UI);
    await expect(page.locator(id("agent-large-name"))).toHaveText("judge-ui");
    await page.reload();
    await expect(page.locator(id("agent-large-name"))).toHaveText("judge-ui", { timeout: 30_000 });
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await page.locator(id("agent-large-close")).click();
    await expect(page.locator(LARGE)).toHaveCount(0);
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
  });

  test("the reading keys scroll it at once, and F6 goes to the title bar and back", async ({ page }) => {
    await open(page);
    const tail = agentsAnswer("tail");
    const [turn] = tail.turns as Record<string, unknown>[];
    tail.turns = Array.from({ length: 60 }, (_, i) => ({
      ...turn,
      id: `t-${String(i + 1).padStart(12, "0")}`,
      ordinal: i,
      role: i % 2 === 0 ? "human" : "assistant",
      items: [{ item: "Prose", text: `synthetic line ${i}` }],
    }));
    await page.route(/\/agents\/[^/]+\/tail(\?.*)?$/, (route) => route.fulfill({ json: tail }));
    await page.locator(id("term-tab-agents")).click();
    await openLarge(page, SECURITY);
    await allTurns(page);
    await page.locator(LARGE).focus();
    await expect(page.locator(LARGE)).toContainText("synthetic line 59");
    await expect(page.locator(LARGE)).toBeFocused();
    const list = page.locator(`${LARGE} ${id("agent-turns-scroll")}`);
    const top = (): Promise<number> => list.evaluate((e) => Math.round(e.scrollTop));
    await expect.poll(() => list.evaluate((e) => e.scrollHeight - e.clientHeight - e.scrollTop)).toBeLessThan(4);
    const end = await top();
    expect(end).toBeGreaterThan(200);

    await page.keyboard.press("PageUp");
    await expect.poll(top).toBeLessThan(end - 100);
    await page.keyboard.press("Home");
    await expect(page.locator(LARGE)).toContainText("synthetic line 0");
    await expect(page.locator(id("agent-latest"))).toBeVisible();

    await page.keyboard.press("F6");
    await expect(page.locator(".kb-term__bar :focus")).toHaveCount(1);
    await page.keyboard.press("F6");
    await expect(page.locator(LARGE)).toBeFocused();
    await page.keyboard.press("End");
    await expect(page.locator(id("agent-latest"))).toHaveCount(0);
  });

  test("the link opens in a new tab, and this one stays", async ({ page, context }) => {
    await open(page);
    await page.locator(id("term-tab-agents")).click();
    await page.locator(row(UI)).click();
    const opened = context.waitForEvent("page");
    await page.locator(`${TAB} ${id("agent-larger")}`).click({ modifiers: ["ControlOrMeta"] });
    const tab = await opened;
    await tab.waitForURL(address(UI), { waitUntil: "commit" });
    await tab.close();
    await expect(page.locator(LARGE)).toHaveCount(0);
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
  });

  test("an agent that is not in the list says so and closes", async ({ page }) => {
    await open(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}?agent=${TERM_ID}/${RUN}/a00000000000000ff`);
    await expect(page.locator(id("agent-large-says"))).toContainText("not in the list", { timeout: 30_000 });
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await page.locator(id("agent-large-says-close")).click();
    await expect(page.locator(LARGE)).toHaveCount(0);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live");
  });
});
