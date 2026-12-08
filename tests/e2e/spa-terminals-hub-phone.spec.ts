import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// HUBPHONE - the Terminals hub on a phone: a single 44 px column with the
// needs-you row first, a sideways-scrolling filter strip, a fixed New session
// bar, one history entry per open/Back, and a launch sheet whose footer is
// always inside the viewport. Phone projects only (see PHONE_SPEC); transport
// is the fake tap.

const BLOCKED_ID = "t-e2e-blocked";
const ENDED_ID = "t-e2e-ended";

function row(id: string, o: Record<string, unknown> = {}) {
  return {
    id,
    harness: "omp",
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
    session_id: null,
    state: "working",
    blocked: false,
    ...o,
  };
}

async function threeTerms(page: Page): Promise<void> {
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        terms: [
          row(TERM_ID),
          // Distinct project + harness make the filter strip longer than 360 px.
          row(BLOCKED_ID, { harness: "claude", cwd: "/synthetic/project-with-a-long-name", blocked: true }),
          row(ENDED_ID, { harness: "codex", cwd: "/synthetic/another-long-project-name", pane_dead: true }),
          row("t-e2e-4", { harness: "grok", cwd: "/synthetic/yet-another-project-name" }),
          row("t-e2e-5", { harness: "opencode", cwd: "/synthetic/fifth-project-with-name" }),
        ],
      }),
    });
  });
}

const VIEWPORTS = [
  { width: 360, height: 640 },
  { width: 390, height: 844 },
];

const LONG_CWD = `/synthetic/${"deep-directory-name/".repeat(9)}leaf`; // > 190 chars

function resumeRows(): unknown[] {
  return Array.from({ length: 12 }, (_, i) => ({
    id: `d${i}`,
    kb: "mem",
    artifact_id: `a${i}`,
    session_id: `sid-e2e-${i}`,
    started_at: 1760000000 + i,
    ended_at: 1760000010 + i,
    duration_ms: 10000,
    message_count: 1,
    memory_count: 0,
    source_relative: `t${i}.html`,
    display_name: `Synthetic resume session number ${i} with a fairly long title`,
    harness: "codex",
    cwd: i === 0 ? LONG_CWD : `/synthetic/${"long-cwd-segment/".repeat(4)}${i}`,
    checks: [],
    unnamed_edits: [],
    unnamed_edits_total: 0,
    memory_ids: [],
    resume: "",
  }));
}

async function inViewport(page: Page, testid: string): Promise<void> {
  const loc = page.locator(`[data-testid="${testid}"]`);
  await expect(loc).toBeVisible();
  const box = await loc.boundingBox();
  const vh = await page.evaluate(() => window.visualViewport?.height ?? window.innerHeight);
  const vw = await page.evaluate(() => window.visualViewport?.width ?? window.innerWidth);
  expect(box, testid).not.toBeNull();
  expect(box!.y, `${testid} top`).toBeGreaterThanOrEqual(0);
  expect(box!.y + box!.height, `${testid} bottom`).toBeLessThanOrEqual(vh + 0.5);
  expect(box!.x, `${testid} left`).toBeGreaterThanOrEqual(0);
  expect(box!.x + box!.width, `${testid} right`).toBeLessThanOrEqual(vw + 0.5);
}

test.describe("HUBPHONE hub list on a phone", () => {
  test("360x640: no sideways scroll, blocked row first with its tier, 44 px targets, New session in view", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals`);
    const rows = page.locator('[data-testid="hub-row"]');
    await expect(rows.first()).toBeVisible({ timeout: 20_000 });
    await expect(rows.first()).toHaveAttribute("data-term", BLOCKED_ID);
    await expect(rows.first()).toHaveAttribute("data-tier", "needs");
    await expect(rows.first().locator(".kb-hub__tier")).toHaveText("needs you");
    const fit = await page.evaluate(() => ({ inner: window.innerWidth, doc: document.documentElement.scrollWidth }));
    expect(fit.doc, "document scrollWidth").toBeLessThanOrEqual(fit.inner);
    // BSNAP VISFIX D4: the row's only button on a phone is the one Actions button (Pin and End live in its menu).
    for (const sel of ['[data-testid="hub-live"] [data-testid="hub-row"]', '[data-testid="hub-live"] [data-testid="hub-actions-menu"]', ".kb-hub__chip"]) {
      const boxes = await page.locator(sel).evaluateAll((els) =>
        els.map((e) => {
          const r = e.getBoundingClientRect();
          return { w: r.width, h: r.height };
        }),
      );
      expect(boxes.length, sel).toBeGreaterThan(0);
      for (const b of boxes) {
        expect(b.h, `${sel} height`).toBeGreaterThanOrEqual(43.5);
        expect(b.w, `${sel} width`).toBeGreaterThanOrEqual(43.5);
      }
    }
    await inViewport(page, "hub-new");
    const bar = await page.locator('[data-testid="hub-new"]').boundingBox();
    expect(bar!.height).toBeGreaterThanOrEqual(43.5);
    // The slot exists in every row (4 live + the ended one inside its closed group).
    await expect(page.locator('[data-slot="hub-row-actions"]')).toHaveCount(5);
  });

  // BSNAP VISFIX D4: ONE 44 px actions button per row; Pin and End/Remove are menu items.
  test("360x640: one actions button per row, a legible title, an on-screen menu, End from the menu kills once", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const TITLE_ID = "t-e2e-title";
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          terms: [row(TITLE_ID, { session_id: "sid-e2e-title", cwd: "/synthetic/workspace-alpha" }), row(ENDED_ID, { pane_dead: true })],
        }),
      });
    });
    let kills = 0;
    await page.route(`**/api/terms/${TITLE_ID}/kill`, (route) => {
      kills += 1;
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ exit_code: 0 }) });
    });
    await page.goto(`${BASE}/terminals`);
    const item = page.locator(`[data-testid="hub-item"][data-term="${TITLE_ID}"]`);
    await expect(item).toBeVisible({ timeout: 20_000 });

    // One button in the actions slot; no direct Pin or End.
    await expect(item.locator('[data-testid="hub-actions"] button')).toHaveCount(1);
    await expect(item.locator('[data-testid="hub-pin"]')).toHaveCount(0);
    await expect(item.locator('[data-testid="kb-term-end"]')).toHaveCount(0);
    const menuBtn = (await item.locator('[data-testid="hub-actions-menu"]').boundingBox())!;
    expect(menuBtn.width).toBeGreaterThanOrEqual(43.5);
    expect(menuBtn.height).toBeGreaterThanOrEqual(43.5);

    // The row link keeps the width: at least 60% of the item, and a 15-char title is not clipped.
    const itemBox = (await item.boundingBox())!;
    const linkBox = (await item.locator('[data-testid="hub-row"]').boundingBox())!;
    expect(linkBox.width / itemBox.width, `link ${linkBox.width} of ${itemBox.width}`).toBeGreaterThanOrEqual(0.6);
    const name = await item.locator(".kb-hub__name").evaluate((el) => ({ text: el.textContent ?? "", sw: el.scrollWidth, cw: el.clientWidth }));
    expect(name.text.length).toBeGreaterThanOrEqual(12);
    expect(name.sw, `title ${JSON.stringify(name)} is not truncated`).toBeLessThanOrEqual(name.cw);

    // The menu opens inside the viewport and carries Pin and End as menu items.
    await item.locator('[data-testid="hub-actions-menu"]').click();
    const menu = item.locator(".kb-hubact__menu");
    await expect(menu).toBeVisible();
    const mb = (await menu.boundingBox())!;
    expect(mb.x, "menu left").toBeGreaterThanOrEqual(0);
    expect(mb.x + mb.width, "menu right").toBeLessThanOrEqual(360 + 0.5);
    await expect(item.locator('[data-testid="hub-pin"]')).toHaveAttribute("role", "menuitem");
    await expect(item.locator('[data-testid="kb-term-end"]')).toHaveText("End");

    // End from the menu: confirm first, then exactly one kill.
    await item.locator('[data-testid="kb-term-end"]').click();
    await page.locator(".confirm__go").click({ timeout: 10_000 });
    await expect.poll(() => kills, { timeout: 10_000 }).toBe(1);
    await page.waitForTimeout(300);
    expect(kills).toBe(1);
  });

  // BSNAP VISFIX D5: "Clear ended" is a quiet text button at the right of the summary row.
  test("360x640: Clear ended is a borderless 44 px text button on the summary's right edge", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals`);
    const clear = page.locator('[data-testid="hub-clear-ended"]');
    await expect(clear).toBeVisible({ timeout: 20_000 });
    const cb = (await clear.boundingBox())!;
    const sb = (await page.locator('[data-testid="hub-ended"] > summary').boundingBox())!;
    expect(cb.height).toBeGreaterThanOrEqual(43.5);
    expect(await clear.evaluate((el) => getComputedStyle(el).borderTopWidth)).toBe("0px");
    const gap = sb.x + sb.width - (cb.x + cb.width);
    expect(gap, `right gap ${gap}`).toBeGreaterThanOrEqual(-0.5);
    expect(gap, `right gap ${gap}`).toBeLessThanOrEqual(24);
  });

  test("the New session bar is also there while the list is empty", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms: [] }) });
    });
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator('[data-testid="hub-empty"]')).toBeVisible({ timeout: 20_000 });
    await inViewport(page, "hub-new");
  });

  test("the filter strip scrolls sideways inside itself while the page does not", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals`);
    const strip = page.locator(".kb-hub__filters");
    await expect(strip).toBeVisible({ timeout: 20_000 });
    const m = await strip.evaluate((el) => ({ sw: el.scrollWidth, cw: el.clientWidth, h: el.getBoundingClientRect().height }));
    expect(m.sw, "strip is wider than its box").toBeGreaterThan(m.cw);
    expect(m.h, "one line, not a wrapped pile").toBeLessThan(100);
    await strip.evaluate((el) => {
      el.scrollLeft = el.scrollWidth;
    });
    expect(await strip.evaluate((el) => el.scrollLeft)).toBeGreaterThan(0);
    const fit = await page.evaluate(() => ({ inner: window.innerWidth, doc: document.documentElement.scrollWidth }));
    expect(fit.doc).toBeLessThanOrEqual(fit.inner);
    await expect(page.locator('[data-testid="hub-chip"]').first()).toHaveText("Needs you");
  });

  test("a row opens /terminals/<id>; platform Back returns to the hub with one entry, a second Back leaves it", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals?needs=1`);
    const first = page.locator('[data-testid="hub-row"]').first();
    await expect(first).toBeVisible({ timeout: 20_000 });
    const before = await page.evaluate(() => history.length);
    await first.click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${BLOCKED_ID}$`));
    expect(await page.evaluate(() => history.length)).toBe(before + 1);
    await page.goBack();
    await expect(page).toHaveURL(/\/terminals\?needs=1$/);
    await expect(page.locator('[data-testid="hub-page"]')).toBeVisible();
    await page.goBack();
    await expect.poll(() => page.url()).not.toMatch(/\/terminals/);
  });

  test("the New session bar sits above the bottom tab bar and the last row clears it", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator('[data-testid="hub-row"]').first()).toBeVisible({ timeout: 20_000 });
    const tabbar = page.locator(".kb-tabbar");
    await expect(tabbar).toBeVisible();
    const tb = (await tabbar.boundingBox())!;
    const nb = (await page.locator('[data-testid="hub-new"]').boundingBox())!;
    expect(nb.y + nb.height, "bar bottom is above the tab bar top").toBeLessThanOrEqual(tb.y + 0.5);
    // Scrolled to the end, the last row's bottom is above the New session bar's top.
    await page.evaluate(() => {
      const els = [document.scrollingElement, ...document.querySelectorAll(".body .view, .kb-hub")];
      for (const el of els) if (el) (el as HTMLElement).scrollTop = (el as HTMLElement).scrollHeight;
    });
    const lastRow = (await page.locator('[data-testid="hub-live"] [data-testid="hub-row"]').last().boundingBox())!;
    expect(lastRow.y + lastRow.height, "last row clears the New session bar").toBeLessThanOrEqual(nb.y + 0.5);
  });

  test("hub -> terminal -> switch to another -> Close lands on the hub, not the first terminal", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals`);
    await page.locator('[data-testid="hub-row"]').first().click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${BLOCKED_ID}$`));
    // PHUI-TERM: the old <select> is gone; the title bar's Terminals button opens the switcher list.
    const sw = page.locator('[data-testid="kb-term-phone-bar"] [data-testid="kb-term-switcher-btn"]');
    await expect(sw).toBeVisible({ timeout: 20_000 });
    await sw.click();
    await page.locator(`[data-testid="kb-term-switcher-row"][data-term="${TERM_ID}"]`).click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await page.locator('[data-testid="kb-term-close"]').click({ timeout: 20_000 });
    await expect(page).toHaveURL(/\/terminals$/);
  });

  test("the panel's close on a phone goes back to the hub", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals`);
    await page.locator('[data-testid="hub-row"]').first().click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${BLOCKED_ID}$`));
    await page.locator('[data-testid="kb-term-close"]').click({ timeout: 20_000 });
    await expect(page).toHaveURL(/\/terminals$/);
    await expect(page.locator('[data-testid="hub-page"]')).toBeVisible();
  });
});

test.describe("HUBPHONE launch sheet stays inside the viewport", () => {
  for (const vp of VIEWPORTS) {
    test(`${vp.width}x${vp.height}: every step's footer is visible, and open+close adds no history entry`, async ({ page }) => {
      await page.setViewportSize(vp);
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await threeTerms(page);
      await page.route(/\/api\/sessions\?/, (route) =>
        route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ sessions: resumeRows(), next_cursor: null }),
        }),
      );
      await page.goto(`${BASE}/terminals`);
      await expect(page.locator('[data-testid="hub-row"]').first()).toBeVisible({ timeout: 20_000 });
      const before = await page.evaluate(() => history.length);

      // Open and cancel: history is unchanged.
      await page.locator('[data-testid="hub-new"]').click();
      await expect(page.locator('[data-testid="launch-dialog"]')).toBeVisible();
      await inViewport(page, "launch-review");
      await inViewport(page, "launch-cancel");
      await page.locator('[data-testid="launch-cancel"]').click();
      await expect(page.locator('[data-testid="launch-dialog"]')).toHaveCount(0);
      expect(await page.evaluate(() => history.length)).toBe(before);

      // Resume tab with 12 tall rows: Cancel is still on screen without scrolling the sheet.
      await page.locator('[data-testid="hub-new"]').click();
      await page.locator('[data-testid="launch-tab-resume"]').click();
      await expect(page.locator('[data-testid="launch-resume-row"]')).toHaveCount(12, { timeout: 15_000 });
      await inViewport(page, "launch-cancel");

      // Pick the 200-char cwd row: the confirm step's footer is in view.
      await page.locator('[data-testid="launch-resume-row"]').first().click();
      await expect(page.locator('[data-testid="launch-confirm-cwd"]')).toContainText("deep-directory-name");
      await inViewport(page, "launch-confirm");
      await inViewport(page, "launch-back");

      // Typed new form with the same long cwd.
      await page.locator('[data-testid="launch-back"]').click();
      await page.locator('[data-testid="launch-tab-new"]').click();
      await page.locator('[data-testid="launch-cwd"]').fill(LONG_CWD);
      await inViewport(page, "launch-review");
      await page.locator('[data-testid="launch-review"]').click();
      await expect(page.locator('[data-testid="launch-confirm-cwd"]')).toContainText("leaf");
      await inViewport(page, "launch-confirm");
      await page.locator('[data-testid="launch-back"]').click();
      await page.locator('[data-testid="launch-cancel"]').click();
      await expect(page.locator('[data-testid="launch-dialog"]')).toHaveCount(0);
      expect(await page.evaluate(() => history.length)).toBe(before);
    });
  }
});
