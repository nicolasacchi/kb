import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// /terminals/_before-off against route mocks: the rows stay where they are while their states change, the arrow keys
// go from row to row, Open and Back return to the same row, and a phone 360 px wide has no sideways scroll.

type Json = Record<string, unknown>;
const golden = JSON.parse(readFileSync(join(__dirname, "..", "fixtures", "terms-pause-v1.json"), "utf8")) as {
  rows: { name: string; row: Json }[];
  memory: { body: Json };
};
const live = golden.rows.find((x) => x.name === "live_with_memory")!.row;
const OTHER = "feed0009";
const NOW = Math.floor(Date.now() / 1000);

const session = (sid: string, state: string): Json => ({
  session_id: sid,
  harness: "claude",
  holder: "agent",
  state,
  source: "hook",
  confidence: "exact",
  since_unix: NOW - 120,
  since_secs: 120,
  resume: "r",
  blocked: false,
  last_line: "All tests pass.",
});

async function install(page: Page): Promise<{ finished: boolean }> {
  const fake = { finished: false };
  const json = (body: unknown) => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/terms", (route) =>
    route.request().method() !== "GET"
      ? route.fallback()
      : route.fulfill(
          json({
            terms: [
              { ...live, id: TERM_ID, session_id: "sid-one", cwd: "/work/one", label: "first job" },
              { ...live, id: OTHER, session_id: "sid-two", cwd: "/work/two", label: "second job" },
            ],
          }),
        ),
  );
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill(json({ sessions: [session("sid-one", fake.finished ? "waiting" : "working"), session("sid-two", "waiting")] })),
  );
  await page.route("**/api/terms/typed?*", (route) =>
    route.fulfill(json({ available: true, terms: [{ id: TERM_ID, typed: false }, { id: OTHER, typed: true }] })),
  );
  await page.route("**/api/terms/memory", (route) => route.fulfill(json(golden.memory.body)));
  return fake;
}

const row = (page: Page, id: string) => page.locator(`[data-testid="rrow"][data-term="${id}"]`);
const tops = async (page: Page): Promise<number[]> =>
  page.locator('[data-testid="rrow"]').evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().top)));

test.describe("before you switch off", () => {
  test("says what it costs, keeps the rows in place and works by keyboard", async ({ page }) => {
    const fake = await install(page);
    await page.goto(`${BASE}/terminals/_before-off`);
    const head = page.locator('[data-testid="before-off-head"]');
    await expect(head).toContainText("You can switch off.", { timeout: 20_000 });
    await expect(head).toContainText("1 has text that was not sent: it is lost.");
    await expect(row(page, TERM_ID)).toContainText("At work");
    const before = await tops(page);

    fake.finished = true;
    await expect(row(page, TERM_ID)).toContainText("Has finished", { timeout: 30_000 });
    expect(await tops(page)).toEqual(before);

    const main = (id: string) => row(page, id).locator('[data-rrow="main"]');
    const order = await page.locator('[data-testid="rrow"]').evaluateAll((els) => els.map((e) => e.getAttribute("data-term")!));
    await main(order[0]).focus();
    await page.keyboard.press("ArrowDown");
    await expect(main(order[1])).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(row(page, order[1]).locator('[data-testid="rrow-lead"]')).toContainText("If you switch off");
  });

  test("Open goes to the terminal and Back returns to the same row", async ({ page }) => {
    await install(page);
    await page.goto(`${BASE}/terminals/_before-off`);
    const open = row(page, TERM_ID).locator('[data-rrow="act"]');
    await expect(open).toHaveText("Open", { timeout: 20_000 });
    await open.click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await page.goBack();
    await expect(open).toBeFocused({ timeout: 20_000 });
  });

  test("fits a phone 360 px wide", async ({ page }) => {
    await install(page);
    await page.setViewportSize({ width: 360, height: 760 });
    await page.goto(`${BASE}/terminals/_before-off`);
    await expect(row(page, TERM_ID)).toBeVisible({ timeout: 20_000 });
    await row(page, TERM_ID).locator('[data-rrow="main"]').click();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(360);
    const box = await row(page, TERM_ID).locator('[data-rrow="act"]').boundingBox();
    expect(box!.height).toBeGreaterThanOrEqual(44);
  });

  // One terminal of each kind. The clock is fixed, and the pictures are only ever the ones CI made.
  const T0 = 1_760_000_000;
  const HIDE = `
    *, *::before, *::after { caret-color: transparent !important; animation: none !important; transition: none !important; }
    .pill-container { display: none !important; }
  `;
  for (const [name, width, height, theme] of [
    ["desktop-dark", 1280, 900, "dark"],
    ["desktop-light", 1280, 900, "light"],
    ["phone", 390, 844, "dark"],
  ] as const) {
    test(`looks as it did: ${name}`, async ({ page }) => {
      await page.clock.setFixedTime(T0 * 1000);
      await install(page);
      const term = (id: string, harness: string, project: string, label: string): Json => ({
        ...live, id, harness, session_id: `sid-${id}`, cwd: `/synthetic/${project}`, label, started_unix: T0 - 7200, blocked: false,
      });
      const said = (id: string, o: Json): Json => ({ ...session(`sid-${id}`, "waiting"), since_unix: T0 - 600, ...o });
      await page.route("**/api/terms", (route) =>
        route.request().method() !== "GET"
          ? route.fallback()
          : route.fulfill({
              json: {
                terms: [
                  term("0ff00001", "claude", "shop", "Orders that wait"),
                  term("0ff00002", "omp", "shop", "The page of the customers"),
                  term("0ff00003", "claude", "recipes", "A page for every soup"),
                  term("0ff00004", "omp", "recipes", "The text of the newsletter"),
                  term("0ff00005", "claude", "garden", "Why the sensor says zero"),
                ],
              },
            }),
      );
      await page.route("**/api/sessions/live-status", (route) =>
        route.fulfill({
          json: {
            sessions: [
              said("0ff00001", { state: "working", last_tool: "Read" }),
              said("0ff00002", {
                state: "working",
                blocked: true,
                blocked_since_unix: T0 - 600,
                request: { kind: "question", question: "Keep the filters on the phone too?", options: ["Yes, all", "Only the two most used", "No, only the search"] },
              }),
              said("0ff00003", { background: { agent: 0, shell: 1, other: 0 } }),
              said("0ff00004", { last_line: "The text is ready, in three versions. The second has 90 words." }),
              said("0ff00005", { last_line: "The cable was loose. The reading is back." }),
            ],
          },
        }),
      );
      await page.route("**/api/terms/typed?*", (route) =>
        route.fulfill({
          json: {
            available: true,
            terms: ["1", "2", "3", "4", "5"].map((n) => ({ id: `0ff0000${n}`, typed: n === "4" ? true : n === "2" ? null : false })),
          },
        }),
      );
      await page.addInitScript((t) => localStorage.setItem("kb:prefs", JSON.stringify({ theme: t })), theme);
      await page.setViewportSize({ width, height });
      await page.goto(`${BASE}/terminals/_before-off`);
      await expect(page.locator('[data-testid="before-off-head"]')).toContainText("1 has text that was not sent", { timeout: 20_000 });
      await row(page, "0ff00002").locator('[data-rrow="main"]').click();
      await expect(row(page, "0ff00002").locator('[data-testid="rrow-question"]')).toContainText("Only the two most used");
      await page.addStyleTag({ content: HIDE });
      await page.evaluate(() => document.fonts.ready);
      await page.waitForTimeout(500);
      await expect(page).toHaveScreenshot(`before-off-${name}.png`, {
        maxDiffPixelRatio: 0.01,
        mask: [page.locator(".kb-statusind"), page.locator("time")],
      });
    });
  }
});
