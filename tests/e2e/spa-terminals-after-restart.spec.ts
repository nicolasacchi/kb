import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal } from "./fixtures/fake-tap.mjs";

// The box after a restart of the machine, against route mocks: a button on every row and one for all, the rows stay
// where they are while the terminals come back, the keyboard goes from row to button, and a phone 360 px wide has no
// sideways scroll.

type Json = Record<string, unknown>;
type Step = "closed" | "queued" | "opening" | "open";
const golden = JSON.parse(readFileSync(join(__dirname, "..", "fixtures", "terms-pause-v1.json"), "utf8")) as {
  rows: { name: string; row: Json }[];
  memory: { body: Json };
};
const rowOf = (name: string): Json => structuredClone(golden.rows.find((x) => x.name === name)!.row);
/** The pictures have a time of their own: 31 December 2026, 10:00. */
const PICTURE_TIME = 1_798_711_200;
let NOW = 0;
test.beforeEach(() => {
  NOW = Math.floor(Date.now() / 1000);
});
test.use({ timezoneId: "UTC" });
const WAS = { feed0001: "working", feed0002: "asked", feed0003: "finished", feed0004: "command" } as const;
type Id = keyof typeof WAS;
const IDS = Object.keys(WAS) as Id[];
const SAYS: Record<Id, Json> = {
  feed0001: { kind: "tool", tool: "Read", text: "notes/a-rather-long-name-of-a-file-in-a-folder.log" },
  feed0002: { kind: "asks", text: "Keep the filters on a phone too? They take half of the screen." },
  feed0003: { kind: "said", text: "All tests pass." },
  feed0004: { kind: "command", text: "Test server" },
};

interface Fake {
  step: Record<Id, Step>;
  told: Set<Id>;
  done: boolean;
  /** The switch, and whether it may begin by itself now. */
  auto: boolean;
  alone: boolean;
  rev: number;
  posts: { act: string; ids: Id[] }[];
}

async function install(page: Page): Promise<Fake> {
  const fake: Fake = { step: { feed0001: "closed", feed0002: "closed", feed0003: "closed", feed0004: "closed" }, told: new Set(), done: false, auto: false, alone: false, rev: 1, posts: [] };
  const json = (body: unknown) => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  const said = (): Json => {
    const line = IDS.filter((t) => fake.step[t] === "queued" || fake.step[t] === "opening").length;
    const rows = IDS.map((t) => ({
      id: t,
      step: fake.step[t],
      was: WAS[t],
      since_unix: NOW - 50_000,
      went_on: false,
      go_on: fake.step[t] === "open" && (WAS[t] === "working" || WAS[t] === "command") && !fake.told.has(t),
      ...(fake.told.has(t) ? { told: "sent" } : {}),
      line: SAYS[t],
    }));
    const round = { started_unix: NOW - 300, stopped_unix: NOW - 40_000, seen_unix: NOW - 40_000, mem_bytes: 7e9, low: false, rows, ...(line > 0 ? { run: { n: IDS.length - line + 1, of: IDS.length } } : {}) };
    return { rev: fake.rev, auto: fake.auto, alone: fake.alone, ...(fake.done ? {} : { round }) };
  };
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const terms = IDS.map((t, i) => {
      const cwd = i < 2 ? "/work/shop" : "/work/garden";
      if (fake.step[t] === "open") return { ...rowOf("live_with_memory"), id: t, cwd, label: `job ${t}`, session_id: `sid-${t}`, started_unix: NOW - 10 };
      const row = rowOf("host_restart_ledger_only");
      (row.ended as Json).at_unix = NOW - 300;
      return { ...row, id: t, cwd, label: `job ${t}` };
    });
    return route.fulfill(json({ terms, restart_rev: fake.done ? null : fake.rev }));
  });
  await page.route("**/api/terms/memory", (route) => route.fulfill(json(golden.memory.body)));
  await page.route("**/api/terms/restart", (route) => {
    // Each read brings the line one step on, as the daemon does with time.
    const opening = IDS.find((t) => fake.step[t] === "opening");
    if (opening !== undefined) fake.step[opening] = "open";
    const next = IDS.find((t) => fake.step[t] === "queued");
    if (next !== undefined) fake.step[next] = "opening";
    if (opening !== undefined || next !== undefined) fake.rev += 1;
    return route.fulfill(json(said()));
  });
  await page.route("**/api/terms/restart/*", (route) => {
    const what = new URL(route.request().url()).pathname.split("/").pop()!;
    if (route.request().method() === "GET") {
      return route.fulfill(json({ id: what, questions: [{ text: "Keep the filters on a phone too?", choices: ["Yes", "No"] }], prompt: "Make the page fit a phone.", answer: "The table fits now.", helpers: [], files: 2, branch: "phone", changed: 7, started_unix: NOW - 60_000 }));
    }
    if (what === "auto") {
      fake.auto = (route.request().postDataJSON() as { on: boolean }).on;
      fake.rev += 1;
      return route.fulfill(json(said()));
    }
    const ids = ((route.request().postDataJSON() as { ids?: Id[] }).ids ?? IDS).slice();
    fake.posts.push({ act: what, ids });
    if (what === "reopen") fake.alone = false;
    if (what === "reopen") for (const t of ids) if (fake.step[t] === "closed") fake.step[t] = "queued";
    if (what === "go-on") for (const t of ids) fake.told.add(t);
    if (what === "done") fake.done = true;
    fake.rev += 1;
    return route.fulfill(json(said()));
  });
  return fake;
}

const box = (page: Page) => page.locator('[data-testid="restart-box"]');
const all = (page: Page) => page.locator('[data-testid="restart-all"]');
const part = (page: Page, id: Id, kind: "main" | "act") => page.locator(`[data-testid="rrow"][data-term="${id}"] [data-rrow="${kind}"]`);
const tops = (page: Page): Promise<number[]> =>
  page.locator('[data-testid="rrow"]').evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().top + (document.querySelector("#main > .view")?.scrollTop ?? 0))));

for (const width of [1280, 360]) {
  test.describe(`after a restart, ${width} px wide`, () => {
    test("one row, then all, then Go on: each starts once and no row moves", async ({ page }) => {
      const fake = await install(page);
      await page.setViewportSize({ width, height: 800 });
      await page.goto(`${BASE}/terminals`);
      await expect(box(page)).toContainText("4 terminals were open", { timeout: 20_000 });
      await expect(all(page)).toHaveText("Reopen all (4)");
      const before = await tops(page);

      await part(page, "feed0003", "act").click();
      await expect(part(page, "feed0003", "act")).toHaveText("Open", { timeout: 20_000 });
      await expect(all(page)).toHaveText("Reopen all (3)");
      expect(await tops(page)).toEqual(before);

      await all(page).dblclick();
      await expect(all(page)).toHaveText("Go on (2)", { timeout: 20_000 });
      await expect(all(page)).toBeFocused();
      await expect(part(page, "feed0002", "act")).toHaveText("Open");
      expect(await tops(page)).toEqual(before);
      expect(fake.posts.map((p) => p.act)).toEqual(["reopen", "reopen"]);
      expect([...fake.posts[1].ids].sort()).toEqual(["feed0001", "feed0002", "feed0004"]);

      // A button that has just become "Go on" takes no press for 700 ms.
      await page.waitForTimeout(800);
      await part(page, "feed0001", "act").click();
      await expect.poll(() => fake.posts.at(-1)).toEqual({ act: "go-on", ids: ["feed0001"] });
      await expect(part(page, "feed0001", "main")).toContainText("Went on");
      await expect(all(page)).toHaveText("Go on (1)");
      await all(page).click();
      await expect(all(page)).toHaveText("Done");
      await page.waitForTimeout(800);
      await all(page).click();
      await expect(box(page)).toHaveCount(0);
      await expect(page.locator('[data-testid="hub-item"]')).toHaveCount(4);
    });

    test("the opened row has the question with its choices, and nothing scrolls sideways", async ({ page }) => {
      await install(page);
      await page.setViewportSize({ width, height: 800 });
      await page.goto(`${BASE}/terminals`);
      await part(page, "feed0002", "main").click({ timeout: 20_000 });
      const details = page.locator('[data-testid="rrow-details"]');
      await expect(details).toContainText("Yes");
      await expect(details).toContainText("phone, 7 changed files");
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
      const button = (await part(page, "feed0002", "act").boundingBox())!;
      expect(button.x + button.width).toBeLessThanOrEqual(width);
      if (width === 360) expect(button.height).toBeGreaterThanOrEqual(44);
    });

    test("the box, closed and with an open row, golden", async ({ page }) => {
      NOW = PICTURE_TIME;
      await page.clock.setFixedTime(NOW * 1000);
      await install(page);
      await page.setViewportSize({ width, height: 1900 });
      await page.goto(`${BASE}/terminals`);
      await expect(all(page)).toHaveText("Reopen all (4)", { timeout: 20_000 });
      await page.evaluate(() => document.fonts.ready);
      await expect.soft(box(page)).toHaveScreenshot(`after-restart-${width}.png`);
      await part(page, "feed0002", "main").click();
      await expect(page.locator('[data-testid="rrow-details"]')).toContainText("phone, 7 changed files");
      await expect.soft(box(page)).toHaveScreenshot(`after-restart-${width}-open.png`);
    });
  });
}

test("by keyboard: from row to row, to the button and back", async ({ page }) => {
  const fake = await install(page);
  await page.goto(`${BASE}/terminals`);
  await expect(all(page)).toHaveText("Reopen all (4)", { timeout: 20_000 });
  const order = await page.locator('[data-testid="rrow"]').evaluateAll((els) => els.map((e) => e.getAttribute("data-term") as "feed0001"));
  await part(page, order[0], "main").focus();
  await page.keyboard.press("ArrowDown");
  await expect(part(page, order[1], "main")).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(part(page, order[1], "act")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect.poll(() => fake.posts).toEqual([{ act: "reopen", ids: [order[1]] }]);
});

test("the switch is off at first; with it on, a page he looks at asks once, and Go on stays his", async ({ page }) => {
  const fake = await install(page);
  await page.goto(`${BASE}/terminals`);
  const alone = page.locator('[data-testid="restart-alone"]');
  await expect(alone).not.toBeChecked({ timeout: 20_000 });
  await alone.click();
  await expect(alone).toBeChecked();
  expect(fake.auto).toBe(true);
  expect(fake.posts).toEqual([]);

  // The next restart: any page of kb will do.
  fake.alone = true;
  fake.rev += 1;
  await page.goto(`${BASE}/settings`);
  await expect.poll(() => fake.posts.map((p) => p.act), { timeout: 20_000 }).toEqual(["reopen"]);
  await expect.poll(() => IDS.every((t) => fake.step[t] === "open"), { timeout: 30_000 }).toBe(true);
  await page.goto(`${BASE}/terminals`);
  await expect(all(page)).toHaveText("Go on (2)", { timeout: 20_000 });
  expect(fake.posts.map((p) => p.act)).toEqual(["reopen"]);
});
