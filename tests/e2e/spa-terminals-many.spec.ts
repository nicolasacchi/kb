import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// One message to several terminals, from the Terminals page (desktop and phone width). The rows and the paste route
// are synthetic, so what the page sends and says is all that is told here; when the daemon refuses is in the unit
// tests of `routes/terms.rs`, and each kind of answer in `many.dom.test.tsx`. CHROMIUM desktop project only.

const ASKS = "t-e2e-asks";
const SHELL = "t-e2e-shell";
const MESSAGE = "if there is anything else, start it in parallel";

interface Fake {
  /** Every paste request: whose terminal, and its body. */
  pastes: Array<{ term: string; intent: string | undefined; body: unknown }>;
  /** The second terminal asks something: the daemon writes nothing there. */
  asks: boolean;
}

function row(id: string, o: Record<string, unknown> = {}) {
  return {
    id,
    harness: "claude",
    cwd: "/synthetic/alpha",
    started_unix: 1760000000,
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
    session_id: null,
    state: "working",
    blocked: false,
    ...o,
  };
}

async function install(page: Page): Promise<Fake> {
  const fake: Fake = { pastes: [], asks: true };
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({ json: { terms: [row(TERM_ID), row(ASKS, { harness: "omp" }), row(SHELL, { harness: "shell" })] } });
  });
  await page.route("**/api/terms/*/paste", (route) => {
    const req = route.request();
    const term = new URL(req.url()).pathname.split("/")[3];
    fake.pastes.push({ term, intent: req.headers()["x-kb-intent"], body: req.postDataJSON() });
    if (term !== ASKS || !fake.asks) return route.fulfill({ json: { paste_only: false, bracketed: true, entered: true } });
    return route.fulfill({
      status: 409,
      contentType: "application/problem+json",
      body: JSON.stringify({ type: "urn:kb:errors:term-blocked", title: "Conflict", detail: "nothing was written" }),
    });
  });
  return fake;
}

const id = (t: string) => `[data-testid="${t}"]`;
const item = (page: Page, term: string) => page.locator(`${id("hub-item")}[data-term="${term}"]`);
const paste = (term: string) => ({ term, intent: "terminal", body: { text: MESSAGE, enter: true, if_free: true } });

test.describe("one message to several terminals", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("chosen by the project's box, sent with Enter; the refused one is tried again, the other is not", async ({ page }) => {
    const fake = await install(page);
    await page.goto(`${BASE}/terminals`);
    const door = page.getByRole("button", { name: "Send to several" });
    await expect(door).toBeVisible({ timeout: 20_000 });
    await expect(page.locator(id("many-check"))).toHaveCount(0);
    await door.click();
    await expect(page.locator(id("many-check"))).toHaveCount(2);
    await expect(item(page, SHELL).locator(id("many-check"))).toHaveCount(0);

    // The box stands beside the row's link, and the link keeps its line.
    const check = (await item(page, ASKS).locator(id("many-check")).boundingBox())!;
    await page.getByRole("checkbox", { name: "All of this project, alpha" }).check();
    await expect(page.locator(id("many-count"))).toHaveText("2 chosen");
    await expect(item(page, ASKS).locator(id("many-note"))).toContainText("omp is working.");
    const link = (await item(page, ASKS).locator(id("hub-row")).boundingBox())!;
    const note = (await item(page, ASKS).locator(id("many-note")).boundingBox())!;
    expect(check.x + check.width).toBeLessThanOrEqual(link.x);
    expect(link.width).toBeGreaterThan(400);
    expect(note.y, "under the row").toBeGreaterThanOrEqual(link.y + link.height - 0.5);

    await page.locator(id("many-text")).fill(MESSAGE);
    await page.keyboard.press("Enter");
    await expect(page.locator(id("many-said"))).toHaveText("Sent to 1. 1 not sent.");
    await expect(item(page, TERM_ID).locator(id("many-note"))).toHaveText("Sent.");
    await expect(item(page, ASKS).locator(id("many-note"))).toHaveText("Not sent. It asks something. Answer that first.");
    expect(fake.pastes).toHaveLength(2);
    expect(fake.pastes).toEqual(expect.arrayContaining([paste(TERM_ID), paste(ASKS)]));

    fake.asks = false;
    await page.getByRole("button", { name: "Try again (1)" }).click();
    await expect(page.locator(id("many-said"))).toHaveText("Sent to 2.");
    expect(fake.pastes.slice(2)).toEqual([paste(ASKS)]);
    await expect(page.locator(id("many-text"))).toHaveValue("");
    await expect(page).toHaveURL(`${BASE}/terminals`);

    await page.locator(id("many-text")).fill("later");
    await page.keyboard.press("Escape");
    await expect(page.locator(id("many-bar"))).toHaveCount(0);
    await expect(page.locator(id("many-check"))).toHaveCount(0);
    await expect(door).toBeFocused();
    await door.click();
    await expect(page.locator(id("many-text"))).toHaveValue("later");
  });
});

test.describe("one message to several terminals at a phone's width", () => {
  test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });

  test("from the More sheet: 44 px targets, the line above the tab bar, nothing wider than the page", async ({ page }) => {
    const fake = await install(page);
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator(id("hub-row")).first()).toBeVisible({ timeout: 20_000 });
    await page.locator(id("hub-menu")).tap();
    await page.locator(id("many-open")).tap();
    const bar = page.locator(id("many-bar"));
    await expect(bar).toBeVisible();
    await expect(page.locator(id("hub-new"))).toBeHidden();

    await item(page, TERM_ID).locator("label").tap();
    await expect(page.locator(id("many-count"))).toHaveText("1 chosen");
    const targets = page.locator(`.kb-many__check, .kb-many__all, ${id("many-text")}, ${id("many-cancel")}, ${id("many-send")}`);
    const boxes = await targets.evaluateAll((els) =>
      els.map((e) => {
        const r = e.getBoundingClientRect();
        return { left: r.left, right: r.right, width: r.width, height: r.height };
      }),
    );
    expect(boxes).toHaveLength(6);
    for (const b of boxes) {
      expect(b.left).toBeGreaterThanOrEqual(0);
      expect(b.right).toBeLessThanOrEqual(360);
      expect(b.width).toBeGreaterThanOrEqual(43.5);
      expect(b.height).toBeGreaterThanOrEqual(43.5);
    }
    const line = (await bar.boundingBox())!;
    const tabs = (await page.locator(".kb-tabbar").boundingBox())!;
    expect(line.y).toBeGreaterThanOrEqual(0);
    expect(line.y + line.height).toBeLessThanOrEqual(tabs.y + 0.5);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

    await page.locator(id("many-text")).fill(MESSAGE);
    await page.locator(id("many-send")).tap();
    await expect(page.locator(id("many-said"))).toHaveText("Sent to 1.");
    expect(fake.pastes).toEqual([paste(TERM_ID)]);
    await page.locator(id("many-cancel")).tap();
    await expect(bar).toHaveCount(0);
    await expect(page.locator(id("hub-new"))).toBeVisible();
  });
});
