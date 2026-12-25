import { test, expect, type Locator, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal } from "./fixtures/fake-tap.mjs";

// The answers of several terminals next to each other. The terminals, their sessions, the conversations and the route
// a message goes to are synthetic, so what the page shows and sends is all that is told here; the address is the
// daemon's own app shell. Which answer is meant and when it is read is in the unit tests. CHROMIUM only.

const id = (t: string): string => `[data-testid="${t}"]`;
const QUESTION = "which synthetic cache is faster?";
const LONG = Array.from({ length: 60 }, (_, i) => `Synthetic paragraph ${i + 1} of a long answer.`).join("\n\n");
const WIDE = `| ${Array.from({ length: 14 }, (_, i) => `synthetic column ${i}`).join(" | ")} |\n|${"---|".repeat(14)}\n| ${Array.from({ length: 14 }, (_, i) => `value ${i}`).join(" | ")} |`;

interface Synthetic {
  id: string;
  name: string;
  answer: string;
}
const TERMS: Synthetic[] = [
  { id: "t-e2e-one", name: "Synthetic one", answer: `The first.\n\n${LONG}` },
  { id: "t-e2e-two", name: "Synthetic two", answer: `The second.\n\n${WIDE}\n\n${LONG}` },
  { id: "t-e2e-three", name: "Synthetic three", answer: "The third." },
  { id: "t-e2e-four", name: "Synthetic four", answer: "The fourth." },
];

async function install(page: Page, terms: Synthetic[]): Promise<Array<{ term: string; body: unknown }>> {
  const sent: Array<{ term: string; body: unknown }> = [];
  const start = Math.floor(Date.now() / 1000);
  let since = start - 7200;
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      json: {
        terms: terms.map((t) => ({
          id: t.id,
          harness: "claude",
          cwd: "/synthetic/alpha",
          started_unix: start - 7200,
          resume_sid: null,
          pane_pid: 1,
          cols: 120,
          rows: 40,
          bracket_paste_flag: true,
          pane_dead: false,
          exit_code: null,
          grid_owner: "local:1",
          conf_version: 1,
          anchor_pid: null,
          stale: false,
          session_id: `sid-${t.id}`,
          state: "waiting",
          blocked: false,
          label: t.name,
        })),
      },
    });
  });
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      json: {
        sessions: terms.map((t) => ({
          session_id: `sid-${t.id}`,
          harness: "claude",
          holder: "human",
          state: "waiting",
          source: "hook",
          confidence: "observed",
          since_unix: since,
          since_secs: 1,
          resume: "",
          term: t.id,
          blocked: false,
        })),
      },
    }),
  );
  await page.route("**/api/sessions/*/view*", (route) => {
    const sid = new URL(route.request().url()).pathname.split("/")[3];
    const t = terms.find((x) => `sid-${x.id}` === sid);
    if (t === undefined) return route.fallback();
    const turn = (ordinal: number, role: string, text: string) => ({ id: `t-${String(ordinal).padStart(12, "0")}`, ordinal, role, ts: null, sidechain: false, agent_id: null, items: [{ item: "Prose", text }], raw_lines: [] });
    const turns = [turn(0, "human", QUESTION), turn(1, "assistant", t.answer), turn(2, "human", "and then?"), turn(3, "assistant", "Another answer.")];
    return route.fulfill({
      json: {
        grammar: "session-view/1",
        session_id: sid,
        kb: "mem",
        artifact_id: "synthetic",
        turns_total: turns.length,
        turns_returned: turns.length,
        turns,
        conversation: { schema: "conversation/1", total: 0, from: null, next_cursor: null, capture_gen: `${start + 3600}-${turns.length}`, unchanged: false, rows: [] },
      },
    });
  });
  await page.route("**/api/terms/*/paste", (route) => {
    const req = route.request();
    sent.push({ term: new URL(req.url()).pathname.split("/")[3], body: req.postDataJSON() });
    since = Math.floor(Date.now() / 1000) + 5;
    return route.fulfill({ json: { entered: true } });
  });
  return sent;
}

const column = (page: Page, t: Synthetic): Locator => page.locator(`[data-compare-column="${t.id}"]`);
const box = (page: Page, t: Synthetic): Locator => page.locator(`[data-compare-body="${t.id}"]`);
const top = (l: Locator): Promise<number> => l.evaluate((el) => el.scrollTop);
const address = (terms: Synthetic[]): string => `${BASE}/terminals/_compare?t=${terms.map((t) => t.id).join(",")}`;
/** The question as Send to several keeps it. */
const remember = (page: Page, terms: Synthetic[]): Promise<void> =>
  page.addInitScript(
    ({ text, ids, at }) => localStorage.setItem("kb.term.compare", JSON.stringify({ text, at, asked: ids, columns: ids })),
    { text: QUESTION, ids: terms.map((t) => t.id), at: Date.now() - 3_600_000 },
  );

test.describe("Compare answers, desktop", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("from the result of a message to its answers, next to each other", async ({ page }) => {
    const three = TERMS.slice(0, 3);
    const sent = await install(page, three);
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator(id("hub-row")).first()).toBeVisible({ timeout: 20_000 });
    await expect(page.locator(id("hub-compare"))).toHaveCount(0);
    await page.locator(id("many-open")).click();
    await page.locator(id("many-all")).check();
    await page.locator(id("many-text")).fill(QUESTION);
    await page.keyboard.press("Enter");
    await expect(page.locator(id("many-said"))).toHaveText("Sent to 3.");
    expect(sent).toHaveLength(3);
    await page.locator(id("many-compare")).click();
    await expect(page).toHaveURL(/\/terminals\/_compare\?t=/);
    await expect(page.locator(id("compare-column"))).toHaveCount(3);
    await expect(page.getByText(QUESTION)).toHaveCount(1);

    // Back, the page is still a press away.
    await page.keyboard.press("Escape");
    await expect(page).toHaveURL(`${BASE}/terminals`);
    await expect(page.getByRole("link", { name: "Compare", exact: true })).toBeVisible();
  });

  test("equal columns that scroll on their own, together when asked to; a wide table stays inside its column", async ({ page }) => {
    const three = TERMS.slice(0, 3);
    await install(page, three);
    await remember(page, three);
    await page.goto(address(three));
    for (const t of three) await expect(column(page, t).locator(id("compare-text"))).toContainText(t.answer.split("\n")[0], { timeout: 20_000 });
    const widths = await page.locator(id("compare-column")).evaluateAll((els) => els.map((e) => e.getBoundingClientRect().width));
    expect(Math.max(...widths) - Math.min(...widths)).toBeLessThanOrEqual(1);
    expect(Math.min(...widths)).toBeGreaterThanOrEqual(320);
    await expect(page.getByRole("navigation", { name: "Terminals that are compared" })).toBeHidden();

    const [one, two] = [box(page, three[0]), box(page, three[1])];
    const table = two.locator(".kb-cvmd__tablewrap");
    expect(await table.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
    expect(await two.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    // The page itself does not scroll, and the field stays in sight.
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await expect(page.locator(id("compare-ask-send"))).toBeInViewport();

    await one.hover();
    await page.mouse.wheel(0, 300);
    await expect.poll(() => top(one)).toBeGreaterThan(200);
    expect(await top(two)).toBe(0);
    await page.getByRole("switch", { name: "Scroll together" }).click();
    await expect.poll(async () => Math.abs((await top(two)) - (await top(one)))).toBeLessThanOrEqual(1);
    await two.hover();
    await page.mouse.wheel(0, 300);
    await expect.poll(() => top(one)).toBeGreaterThan(500);

    await one.focus();
    await page.keyboard.press("ArrowRight");
    await expect(two).toBeFocused();
  });

  test("more columns than fit scroll sideways under a strip with every name", async ({ page }) => {
    await install(page, TERMS);
    await remember(page, TERMS);
    await page.goto(address(TERMS));
    await expect(column(page, TERMS[0]).locator(id("compare-text"))).toBeVisible({ timeout: 20_000 });
    const names = page.getByRole("navigation", { name: "Terminals that are compared" });
    await expect(names.getByRole("button")).toHaveCount(4);
    await expect(names).toBeVisible();
    await names.getByRole("button", { name: /Synthetic four/ }).click();
    await expect(box(page, TERMS[3])).toBeFocused();
    await expect(column(page, TERMS[3])).toBeInViewport({ ratio: 0.99 });
  });
});

test.describe("Compare answers, phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("one column at a time, reached by its name; 44 px targets, nothing past the edge of the screen", async ({ page }) => {
    await installCloseWatcherStub(page);
    const three = TERMS.slice(0, 3);
    await install(page, three);
    await remember(page, three);
    await page.goto(address(three));
    await expect(column(page, three[0]).locator(id("compare-text"))).toBeVisible({ timeout: 20_000 });
    await expect(column(page, three[1])).not.toBeInViewport({ ratio: 0.1 });
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    const boxes = await page
      .locator(`${id("compare-tab")}, [data-compare-column="${three[0].id}"] .kb-compare__btn, ${id("compare-ask-text")}, ${id("compare-ask-send")}, ${id("compare-hub")}`)
      .evaluateAll((els) => els.map((e) => ({ what: e.textContent, height: e.getBoundingClientRect().height, width: e.getBoundingClientRect().width })));
    expect(boxes).toHaveLength(9);
    for (const b of boxes) {
      expect(b.height, `${b.what} height`).toBeGreaterThanOrEqual(43.5);
      expect(b.width, `${b.what} width`).toBeGreaterThanOrEqual(43.5);
    }
    // The field is above the tab bar.
    const ask = (await page.locator(id("compare-ask")).boundingBox())!;
    expect(ask.y + ask.height).toBeLessThanOrEqual((await page.locator(".kb-tabbar").boundingBox())!.y + 0.5);

    await page.locator(`${id("compare-tab")}[data-term="${three[1].id}"]`).tap();
    await expect(column(page, three[1])).toBeInViewport({ ratio: 0.99 });
    // A swipe is the box's own scrolling: the strip follows it.
    await page.locator(id("compare-columns")).evaluate((el) => el.scrollTo({ left: el.scrollWidth }));
    await expect(page.locator(`${id("compare-tab")}[data-term="${three[2].id}"]`)).toHaveAttribute("aria-current", "true");
  });
});
