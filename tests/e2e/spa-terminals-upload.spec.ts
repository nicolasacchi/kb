import { test, expect, type Page } from "./fixtures/test";
import { BASE } from "./helpers";
import { SETTLE, boxesOf } from "./fixtures/boxes";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// TITLEHUB - (1) the Terminals hub header carries the compact "Upload a file"
// entry (hub -> pick -> /send-file lists the file), at desktop and phone sizes;
// (2) the "(n) " attention prefix composes with the hub and terminal-page titles.
// Terminals and live-status rows are synthetic route mocks. CHROMIUM only.

const OTHER = "t-other";
const OTHER_SID = "spec-titlehub-other";

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

const termRow = (id: string, sid: string) => ({
  id,
  harness: "claude",
  cwd: "/synthetic",
  started_unix: 1760000000,
  resume_sid: null,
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
  session_id: sid,
});

const liveRow = (sid: string, blocked: boolean) => ({
  session_id: sid,
  harness: "claude",
  holder: "agent",
  state: "working",
  source: "hook",
  confidence: "observed",
  since_unix: 1760000000,
  since_secs: 10,
  resume: "",
  blocked,
});

async function stub(page: Page, blockedOther: boolean): Promise<void> {
  await installFakeTerminal(page, { total: 100, seedLines: 20 });
  await admit(page);
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ terms: [termRow(TERM_ID, SID), termRow(OTHER, OTHER_SID)] }),
    });
  });
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ sessions: [liveRow(SID, false), liveRow(OTHER_SID, blockedOther)] }),
    }),
  );
}

test.describe("TITLEHUB hub upload entry", () => {
  test("desktop: hub header -> Upload a file -> /send-file lists the picked file", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 720 });
    await stub(page, false);
    await page.goto(`${BASE}/terminals`);
    const entry = page.locator('.kb-hub__head [data-testid="upload-entry"]');
    await expect(entry).toBeVisible({ timeout: 20_000 });
    // Header stays one row and nothing overflows horizontally.
    await expect(async () => {
      const { head, btn, nu } = await boxesOf(page, {
        head: ".kb-hub__head",
        btn: '[data-testid="upload-entry-btn"]',
        nu: '[data-testid="hub-new"]',
      });
      expect(Math.abs(btn.y - nu.y)).toBeLessThan(head.height);
      expect(btn.x + btn.width).toBeLessThanOrEqual(nu.x);
    }).toPass(SETTLE);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(1280);
    await page.locator('[data-testid="upload-entry-input"]').setInputFiles([
      { name: "report.txt", mimeType: "text/plain", buffer: Buffer.from("synthetic") },
    ]);
    await expect(page).toHaveURL(/\/send-file$/);
    await expect(page.locator('[data-testid="send-row"]').first()).toContainText("report.txt");
  });

  test("phone 390x844: the entry is an in-flow control of at least 44 px, fully inside the viewport", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await stub(page, false);
    await page.goto(`${BASE}/terminals`);
    const btn = page.locator('[data-testid="upload-entry-btn"]');
    await expect(btn).toBeVisible({ timeout: 20_000 });
    const box = (await btn.boundingBox())!;
    expect(box.height).toBeGreaterThanOrEqual(43.5);
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(390);
    expect(box.y + box.height).toBeLessThanOrEqual(844);
    expect(await page.locator('[data-testid="upload-entry"]').evaluate((e) => getComputedStyle(e).position)).not.toBe("fixed");
    // The New session bar is still the fixed one.
    expect(await page.locator('[data-testid="hub-new"]').evaluate((e) => getComputedStyle(e).position)).toBe("fixed");
  });
});

test.describe("TITLEHUB tab title", () => {
  test("a blocked other terminal prefixes the hub title and the terminal page title", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 720 });
    await stub(page, true);
    const title = () => page.evaluate(() => document.title);
    await page.goto(`${BASE}/terminals`);
    await expect.poll(title, { timeout: 30_000 }).toBe("(1) Terminals · kb");
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect.poll(title, { timeout: 30_000 }).toBe("(1) claude · synthetic — terminal");
  });
});
