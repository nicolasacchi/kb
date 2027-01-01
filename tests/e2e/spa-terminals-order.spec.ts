import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// The operator's own order of the terminals: a row is moved with the mouse, the keys or its menu, and its terminal
// has the same place when it is started again and after a reload. So is a whole project, from its heading. The daemon of the suite has no terminal tier, so
// the list and the order are faked here and keep what the page asks for. CHROMIUM only.

const AT = 1760000000;
const BLOCK = "project:alpha";

interface Ask {
  term: string;
  before?: string;
  after?: string;
  rows: { term: string; block: string }[];
}

function row(id: string, chain: number, o: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id,
    harness: "omp",
    cwd: "/synthetic/alpha",
    started_unix: AT + chain * 10,
    resume_sid: `synthetic-${chain}`,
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
    label: `Terminal ${chain}`,
    pinned: false,
    title: null,
    order_id: chain,
    order_since_unix: AT + chain * 10,
    ...o,
  };
}

interface AskBlock {
  block: string;
  before?: string;
  after?: string;
  blocks: string[];
}

interface Fake {
  rows: Record<string, unknown>[];
  /** The chains that have a place. */
  order: number[];
  asked: Ask[];
  /** The order of the projects; empty while nobody moved one. */
  blocks: string[];
}

const blockOf = (r: Record<string, unknown>): string => (typeof r.group === "string" ? `group:${r.group}` : `project:${String(r.cwd).split("/").pop()}`);

/** A daemon that keeps the order. */
async function fakeOrder(page: Page): Promise<Fake> {
  const s: Fake = { rows: [row("t-1", 1), row("t-2", 2), row("t-3", 3)], order: [], asked: [], blocks: [] };
  const chainOf = (term: string | undefined): number => Number(s.rows.find((r) => r.id === term)?.order_id);
  const listed = (): Record<string, unknown>[] =>
    s.rows.map((r) => {
      const at = s.order.indexOf(Number(r.order_id));
      const block = s.blocks.indexOf(blockOf(r));
      return { ...r, order_fixed: s.order.length > 0, ...(at === -1 ? {} : { order_at: at }), ...(block === -1 ? {} : { order_block: block }) };
    });
  await page.route("**/api/terms", async (route) => {
    const req = route.request();
    if (req.method() === "GET") return route.fulfill({ json: { terms: listed() } });
    if (req.method() !== "POST") return route.fallback();
    // Started again: a new terminal that goes on with the session, so it is of the same chain.
    const { resume_sid: sid } = req.postDataJSON() as { resume_sid?: string };
    const chain = Number(sid?.split("-")[1]);
    s.rows.push(row(TERM_ID, chain, { started_unix: AT + 5000 }));
    return route.fulfill({ status: 201, json: { id: TERM_ID, harness: "omp" } });
  });
  await page.route("**/api/terms/*/kill", (route) => {
    const id = new URL(route.request().url()).pathname.split("/")[3];
    s.rows = s.rows.filter((r) => r.id !== id);
    return route.fulfill({ json: {} });
  });
  await page.route("**/api/terms/order", (route) => {
    const body = route.request().postDataJSON() as Ask | AskBlock;
    if ("block" in body) {
      for (const b of body.blocks) if (!s.blocks.includes(b)) s.blocks.push(b);
      s.blocks = s.blocks.filter((b) => b !== body.block);
      const to = s.blocks.indexOf((body.before ?? body.after) as string);
      s.blocks.splice(to + (body.before === undefined ? 1 : 0), 0, body.block);
      return route.fulfill({ json: { rev: 1 } });
    }
    const ask = body;
    s.asked.push(ask);
    for (const r of ask.rows) if (!s.order.includes(chainOf(r.term))) s.order.push(chainOf(r.term));
    const mine = chainOf(ask.term);
    s.order.splice(s.order.indexOf(mine), 1);
    const to = s.order.indexOf(chainOf(ask.before ?? ask.after));
    s.order.splice(to + (ask.before === undefined ? 1 : 0), 0, mine);
    return route.fulfill({ json: { rev: s.asked.length } });
  });
  await page.route("**/api/terms/order/automatic", (route) => {
    const body = route.request().postDataJSON() as { blocks: string[]; by_name?: boolean };
    if (body.by_name) s.blocks = [];
    else {
      expect(body).toEqual({ blocks: [BLOCK] });
      s.order = [];
    }
    return route.fulfill({ json: { rev: 9 } });
  });
  return s;
}

const live = (page: Page): Locator => page.getByTestId("hub-group-live").getByTestId("hub-row");
const ids = (rows: Locator): Promise<string[]> => rows.evaluateAll((els) => els.map((e) => (e as HTMLElement).dataset.term ?? ""));
const item = (page: Page, id: string): Locator => page.locator(`[data-testid="hub-item"][data-term="${id}"]`);

test("a row that was dragged keeps its place when its terminal is started again, and after a reload", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  await installFakeTerminal(page, { total: 10, seedLines: 10 });
  const s = await fakeOrder(page);
  await page.goto(`${BASE}/terminals`);
  await expect(live(page)).toHaveCount(3, { timeout: 20_000 });
  expect(await ids(live(page))).toEqual(["t-3", "t-2", "t-1"]);

  // The oldest one, to the top.
  await live(page).nth(2).dragTo(live(page).nth(0), { targetPosition: { x: 40, y: 3 } });
  await expect.poll(() => ids(live(page))).toEqual(["t-1", "t-3", "t-2"]);
  expect(s.asked[0]).toMatchObject({ term: "t-1", before: "t-3", rows: [{ term: "t-3", block: BLOCK }, {}, {}] });
  await page.reload();
  await expect.poll(() => ids(live(page)), { timeout: 20_000 }).toEqual(["t-1", "t-3", "t-2"]);

  // Another one asks something: its mark says so, and nothing moves.
  s.rows = s.rows.map((r) => (r.id === "t-2" ? { ...r, blocked: true } : r));
  await page.reload();
  await expect(item(page, "t-2")).toHaveAttribute("data-run", "needs", { timeout: 20_000 });
  expect(await ids(live(page))).toEqual(["t-1", "t-3", "t-2"]);

  // Its program ends. It is started again: a new terminal, where the first one was.
  s.rows = s.rows.map((r) => (r.id === "t-1" ? { ...r, pane_dead: true, state: null } : r));
  await page.reload();
  await expect(live(page)).toHaveCount(2, { timeout: 20_000 });
  await page.getByTestId("hub-group-ended").locator("summary").click();
  await item(page, "t-1").getByTestId("hub-actions-menu").click();
  await page.getByTestId("hub-act-restart").click();
  await page.waitForURL(`**/terminals/${TERM_ID}*`);
  await page.goto(`${BASE}/terminals`);
  await expect.poll(() => ids(live(page)), { timeout: 20_000 }).toEqual([TERM_ID, "t-3", "t-2"]);
  await page.reload();
  await expect.poll(() => ids(live(page)), { timeout: 20_000 }).toEqual([TERM_ID, "t-3", "t-2"]);
});

test("in the column beside a terminal: the keys move the focused row, and the way back is at the head", async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.addInitScript(() => window.localStorage.setItem("kb-term-switch-open", "1"));
  await installFakeTerminal(page, { total: 10, seedLines: 10 });
  const s = await fakeOrder(page);
  s.rows.push(row(TERM_ID, 4));
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  const rows = page.getByTestId("hub-switcher").getByTestId("switch-row");
  await expect(rows).toHaveCount(4, { timeout: 30_000 });
  // The oldest first, and the open one is where its start puts it.
  expect(await ids(rows)).toEqual(["t-1", "t-2", "t-3", TERM_ID]);
  await expect(page.getByTestId("order-menu")).toHaveCount(0);

  await rows.nth(2).focus();
  await page.keyboard.press("Control+Shift+ArrowUp");
  await expect.poll(() => ids(rows)).toEqual(["t-1", "t-3", "t-2", TERM_ID]);
  await expect(rows.nth(1)).toBeFocused();
  await expect(page.getByTestId("order-say")).toHaveText("Terminal 3 moved. It is number 2 of 4.");
  await page.keyboard.press("Control+Shift+ArrowUp");
  await expect.poll(() => ids(rows)).toEqual(["t-3", "t-1", "t-2", TERM_ID]);

  await page.getByTestId("order-menu").click();
  await page.getByRole("menuitem", { name: "Use the automatic order" }).click();
  await expect.poll(() => ids(rows)).toEqual(["t-1", "t-2", "t-3", TERM_ID]);
  await expect(page.getByTestId("order-menu")).toHaveCount(0);
});

test("three terminals of three projects: Alt+Down goes through all of them, Alt+Up back, and no row moves", async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.addInitScript(() => window.localStorage.setItem("kb-term-switch-open", "1"));
  await installFakeTerminal(page, { total: 10, seedLines: 10 });
  const s = await fakeOrder(page);
  s.rows = [row("t-1", 3, { cwd: "/synthetic/alpha" }), row("t-2", 2, { cwd: "/synthetic/beta", blocked: true }), row("t-3", 1, { cwd: "/synthetic/gamma" })];
  await page.goto(`${BASE}/terminals/t-1`);
  const rows = page.getByTestId("hub-switcher").getByTestId("switch-row");
  await expect(rows).toHaveCount(3, { timeout: 30_000 });
  for (const [key, to] of [
    ["Alt+ArrowDown", "t-2"],
    ["Alt+ArrowDown", "t-3"],
    ["Alt+ArrowDown", "t-1"],
    ["Alt+ArrowUp", "t-3"],
    ["Alt+ArrowUp", "t-2"],
    ["Alt+ArrowUp", "t-1"],
  ]) {
    // This tab holds the one it shows before the next step is taken.
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await page.keyboard.press(key);
    await expect(page).toHaveURL(`${BASE}/terminals/${to}`);
    expect(await ids(rows)).toEqual(["t-1", "t-2", "t-3"]);
  }
  await expect(page.getByTestId("switch-disconnect")).toHaveCount(3);
});

test("on a phone a row is moved from its menu", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await installFakeTerminal(page, { total: 10, seedLines: 10 });
  await fakeOrder(page);
  await page.goto(`${BASE}/terminals`);
  await expect(live(page)).toHaveCount(3, { timeout: 20_000 });
  await item(page, "t-1").getByTestId("hub-actions-menu").click();
  await expect(page.getByTestId("hub-act-down")).toBeDisabled();
  await page.getByTestId("hub-act-up").click();
  await expect.poll(() => ids(live(page))).toEqual(["t-3", "t-1", "t-2"]);
});

/** A named group and three projects, each with one terminal. */
function four(s: Fake): void {
  s.rows = [
    row("t-1", 1, { cwd: "/synthetic/alpha" }),
    row("t-2", 2, { cwd: "/synthetic/beta" }),
    row("t-3", 3, { cwd: "/synthetic/gamma" }),
    row("t-4", 4, { cwd: "/synthetic/beta", group: "g-synthetic", group_name: "Fonts" }),
  ];
}
const names = (heads: Locator): Promise<string[]> => heads.allInnerTexts();

test("a project is moved by its heading in the column, and the list, the keys and the page have the same order", async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.addInitScript(() => window.localStorage.setItem("kb-term-switch-open", "1"));
  await installFakeTerminal(page, { total: 10, seedLines: 10 });
  const s = await fakeOrder(page);
  four(s);
  await page.goto(`${BASE}/terminals/t-1`);
  const column = page.getByTestId("hub-switcher");
  const heads = column.locator("[data-block-head]");
  const rows = column.getByTestId("switch-row");
  await expect(rows).toHaveCount(4, { timeout: 30_000 });
  expect(await names(heads)).toEqual(["Fonts", "alpha", "beta", "gamma"]);
  await expect(page.getByTestId("order-blocks")).toHaveCount(0);

  // With the mouse: the last one, above the group.
  const first = column.getByTestId("switch-block").first();
  await heads.nth(3).dragTo(first, { targetPosition: { x: 40, y: 3 } });
  await expect.poll(() => names(heads)).toEqual(["gamma", "Fonts", "alpha", "beta"]);
  // With the keys: the focus stays on the heading.
  await heads.nth(3).focus();
  await page.keyboard.press("Control+Shift+ArrowUp");
  const want = ["gamma", "Fonts", "beta", "alpha"];
  await expect.poll(() => names(heads)).toEqual(want);
  await expect(heads.nth(2)).toBeFocused();
  await expect(page.getByTestId("order-say")).toHaveText("beta moved. It is number 3 of 4.");
  expect(await ids(rows)).toEqual(["t-3", "t-4", "t-2", "t-1"]);

  // The same in the small column, which has no headings, and after a reload.
  await page.keyboard.press("Alt+Shift+J");
  await expect(heads.first()).toBeHidden();
  expect(await ids(rows)).toEqual(["t-3", "t-4", "t-2", "t-1"]);
  await page.reload();
  await expect.poll(() => ids(rows), { timeout: 30_000 }).toEqual(["t-3", "t-4", "t-2", "t-1"]);
  await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await page.keyboard.press("Alt+ArrowDown");
  await expect(page).toHaveURL(`${BASE}/terminals/t-3`);

  await page.goto(`${BASE}/terminals`);
  const pageHeads = page.getByTestId("hub-groups").locator("[data-block-head]");
  await expect.poll(() => names(pageHeads), { timeout: 20_000 }).toEqual(want);
  // And back.
  await page.locator('[data-testid="hub-group"][data-project="alpha"]').getByTestId("order-menu").click();
  await page.getByRole("menuitem", { name: "Back to order by name" }).click();
  await expect.poll(() => s.blocks).toEqual([]);
  await page.goto(`${BASE}/terminals/t-1`);
  await expect.poll(() => ids(rows), { timeout: 30_000 }).toEqual(["t-4", "t-1", "t-2", "t-3"]);
});

test("on the Terminals page a project is dragged by its heading", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await installFakeTerminal(page, { total: 10, seedLines: 10 });
  four(await fakeOrder(page));
  await page.goto(`${BASE}/terminals`);
  const heads = page.getByTestId("hub-groups").locator("[data-block-head]");
  // The newest project first, after the group.
  await expect.poll(() => names(heads), { timeout: 20_000 }).toEqual(["Fonts", "gamma", "beta", "alpha"]);
  await heads.nth(3).dragTo(page.getByTestId("hub-group").nth(1), { targetPosition: { x: 40, y: 3 } });
  await expect.poll(() => names(heads)).toEqual(["Fonts", "alpha", "gamma", "beta"]);
  await page.reload();
  await expect.poll(() => names(heads), { timeout: 20_000 }).toEqual(["Fonts", "alpha", "gamma", "beta"]);
});

test.describe("a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("on a phone a project is moved from the menu of its heading", async ({ page }) => {
    await installFakeTerminal(page, { total: 10, seedLines: 10 });
    four(await fakeOrder(page));
    await page.goto(`${BASE}/terminals`);
    const heads = page.getByTestId("hub-groups").locator("[data-block-head]");
    await expect.poll(() => names(heads), { timeout: 20_000 }).toEqual(["Fonts", "gamma", "beta", "alpha"]);
    await expect(page.locator("[data-block-grip][draggable]")).toHaveCount(0);
    const button = page.locator('[data-testid="hub-group"][data-project="gamma"]').getByTestId("order-menu");
    const box = await button.boundingBox();
    expect(Math.min(box?.width ?? 0, box?.height ?? 0)).toBeGreaterThanOrEqual(44);
    await button.click();
    await page.getByRole("menuitem", { name: "Move up" }).click();
    await expect.poll(() => names(heads)).toEqual(["gamma", "Fonts", "beta", "alpha"]);
  });
});
