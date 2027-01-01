import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { SETTLE, boxesOf } from "./fixtures/boxes";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// HUBPHONE - the Terminals hub on a phone: a single column of 52 px row cards with
// the needs-you row first, a sideways-scrolling filter strip, a floating New session
// button (PHUIHUB), one history entry per open/Back, and a launch sheet whose footer is
// always inside the viewport. TERMUI: the cards sit under one header line per project
// (the project that needs you first), with a tally of every terminal by state above
// the filters. Phone projects only (see PHONE_SPEC); transport is the fake tap.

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

/** Names every element that reaches past the viewport's right edge (so a failing "no sideways scroll" says who). */
async function pastRight(page: Page): Promise<string> {
  return page.evaluate(() => {
    const w = window.innerWidth;
    const out: string[] = [];
    for (const e of Array.from(document.querySelectorAll("body *"))) {
      // Inside the filter strip the chips legitimately run past the edge (it scrolls); the strip's own box is reported.
      if (e.parentElement?.closest(".kb-hub__filters")) continue;
      const r = e.getBoundingClientRect();
      if (r.width > 0 && r.right > w + 0.5) {
        const el = e as HTMLElement;
        out.push(`${e.tagName.toLowerCase()}.${String(el.className).slice(0, 60)}[${el.dataset.testid ?? ""}] right=${Math.round(r.right)} pos=${getComputedStyle(el).position}`);
      }
    }
    const de = document.documentElement;
    return `scrollWidth=${de.scrollWidth} clientWidth=${de.clientWidth} bodyScrollWidth=${document.body.scrollWidth} :: ${out.slice(0, 12).join(" | ")}`;
  });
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
  test("360x640: no sideways scroll, blocked row first with its state, 44 px targets, New session in view", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals`);
    const rows = page.locator('[data-testid="hub-row"]');
    await expect(rows.first()).toBeVisible({ timeout: 20_000 });
    await expect(rows.first()).toHaveAttribute("data-term", BLOCKED_ID);
    await expect(rows.first()).toHaveAttribute("data-tier", "needs");
    // PHUIHUB: no tier badge; the state is the run badge (a mark plus its word), and it is in the link's name.
    await expect(rows.first().locator(".kb-hub__tier")).toHaveCount(0);
    const badge = rows.first().locator('[data-testid="run-badge"]');
    await expect(badge).toHaveAttribute("data-run", "needs");
    await expect(badge.locator(".kb-runbadge__word")).toHaveText("needs you");
    // The link is named by what it shows (no aria-label over its content).
    await expect(rows.first()).not.toHaveAttribute("aria-label", /.*/);
    for (const part of [/needs you/, /starting…/, /Waiting for you/]) await expect(rows.first()).toHaveAccessibleName(part);
    // TERMUI: the card says what the terminal is doing on its second line; the desktop facts line is not drawn.
    await expect(rows.first().locator('[data-testid="hub-headline"]')).toHaveText("Waiting for you");
    await expect(page.locator('[data-testid="hub-facts"]')).toHaveCount(0);
    // One header line per project, the one that needs you first; the tally of all five terminals leads the page.
    const groups = page.locator('[data-testid="hub-group"]');
    await expect(groups).toHaveCount(5);
    await expect(groups.first()).toHaveAttribute("data-project", "project-with-a-long-name");
    await expect(groups.first()).toHaveAttribute("data-run", "needs");
    await expect(groups.first().locator('[data-testid="hub-group-summary"]')).toHaveText("1 needs you");
    await expect(page.locator('[data-testid="hub-tally"]')).toBeVisible();
    const fit = await page.evaluate(() => ({ inner: window.innerWidth, doc: document.documentElement.scrollWidth }));
    expect(fit.doc, `document scrollWidth; past the right edge: ${await pastRight(page)}`).toBeLessThanOrEqual(fit.inner);
    // The row's only button on a phone is the one More button (Pin and End live in its sheet).
    for (const sel of ['[data-testid="hub-group-live"] [data-testid="hub-row"]', '[data-testid="hub-group-live"] [data-testid="hub-actions-menu"]', ".kb-hub__chip"]) {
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
    // The slot exists in every row: 4 live + the ended one, whose project has nothing running, so its
    // Completed group is open and the card is drawn (a 44 px More like the others).
    await expect(page.locator('[data-slot="hub-row-actions"]')).toHaveCount(5);
    const done = page.locator('[data-testid="hub-group"][data-project="another-long-project-name"] [data-testid="hub-group-ended"]');
    await expect(done.locator("summary")).toContainText("Ended (1)");
    await expect(done).toHaveJSProperty("open", true);
    const endedMore = (await done.locator('[data-testid="hub-actions-menu"]').boundingBox())!;
    expect(endedMore.height, "ended row More height").toBeGreaterThanOrEqual(43.5);
    expect(endedMore.width, "ended row More width").toBeGreaterThanOrEqual(43.5);
  });

  // BSNAP VISFIX D4: ONE 44 px actions button per row; Pin and End/Remove are menu items.
  test("360x640: one More button per row, a legible title, an on-screen sheet, End from the sheet kills once", async ({ page }) => {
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

    // The row sheet opens over the page, inside the viewport, with the six icon verbs for a live row.
    await item.locator('[data-testid="hub-actions-menu"]').click();
    const sheet = page.locator("#kb-hub-row-sheet");
    await expect(sheet).toBeVisible();
    const mb = (await sheet.boundingBox())!;
    expect(mb.x, "sheet left").toBeGreaterThanOrEqual(0);
    expect(mb.x + mb.width, "sheet right").toBeLessThanOrEqual(360 + 0.5);
    expect(mb.y + mb.height, "sheet bottom").toBeLessThanOrEqual(640 + 0.5);
    for (const t of ["hub-pin", "hub-act-rename", "hub-act-duplicate", "hub-act-copy", "kb-term-end"]) {
      const it = sheet.locator(`[data-testid="${t}"]`);
      await expect(it).toBeVisible();
      expect((await it.boundingBox())!.height, `${t} row height`).toBeGreaterThanOrEqual(47.5);
      await expect(it.locator("svg")).toHaveCount(1);
    }
    await expect(sheet.locator('[data-testid="kb-term-end"]')).toHaveText("End");

    // End from the sheet: confirm first, then exactly one kill.
    await sheet.locator('[data-testid="kb-term-end"]').click();
    await page.locator(".confirm__go").click({ timeout: 10_000 });
    await expect.poll(() => kills, { timeout: 10_000 }).toBe(1);
    await page.waitForTimeout(300);
    expect(kills).toBe(1);
  });

  // TERMUI: "Clear ended" is one worded button (a Trash and its words) under the projects, at the right
  // end of its row. It used to be a trash icon on the Ended summary's row (PHUIHUB), named by aria-label only.
  test("360x640: Clear ended is a worded 44 px button under the projects, right-aligned and clear of New session", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals`);
    const clear = page.locator('[data-testid="hub-clear-ended"]');
    await expect(clear).toHaveCount(1, { timeout: 20_000 });
    await expect(clear).toHaveText("Clear ended");
    await expect(clear).toHaveAccessibleName("Clear ended");
    await expect(clear.locator("svg")).toHaveCount(1);
    // Never inside a project's Completed group (a button inside a <summary> toggles the group).
    await expect(page.locator('[data-testid="hub-group"] [data-testid="hub-clear-ended"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="hub-tools"] > [data-testid="hub-clear-ended"]')).toHaveCount(1);
    // On a phone End all live stays in the header's More sheet: the row holds this one button.
    await expect(page.locator('[data-testid="hub-tools"] [data-testid="hub-end-all"]')).toHaveCount(0);
    await expect(async () => {
      // Scrolled to the end, whatever scrolls.
      await page.evaluate(() => {
        const els = [document.scrollingElement, ...document.querySelectorAll(".body .view, .kb-hub")];
        for (const el of els) if (el) (el as HTMLElement).scrollTop = (el as HTMLElement).scrollHeight;
      });
      const { cb, gb, nb } = await boxesOf(page, {
        cb: '[data-testid="hub-clear-ended"]',
        gb: '[data-testid="hub-groups"]',
        nb: '[data-testid="hub-new"]',
      });
      expect(cb.height).toBeGreaterThanOrEqual(43.5);
      expect(cb.width).toBeGreaterThanOrEqual(43.5);
      expect(cb.y, "under the last project").toBeGreaterThanOrEqual(gb.y + gb.height - 0.5);
      const gap = gb.x + gb.width - (cb.x + cb.width);
      expect(gap, `right gap ${gap}`).toBeGreaterThanOrEqual(-0.5);
      expect(gap, `right gap ${gap}`).toBeLessThanOrEqual(1);
      expect(cb.x, "inside the viewport").toBeGreaterThanOrEqual(0);
      expect(cb.y + cb.height, "clear of the New session button").toBeLessThanOrEqual(nb.y + 0.5);
    }).toPass(SETTLE);
    // It asks before it removes anything.
    await clear.click();
    await expect(page.locator(".confirm__title")).toHaveText("Remove 1 ended terminal");
    await expect(page.locator(".confirm__go")).toBeVisible();
  });

  test("the New session button is also there while the list is empty, with an inline one in the card", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms: [] }) });
    });
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator('[data-testid="hub-empty"]')).toBeVisible({ timeout: 20_000 });
    await inViewport(page, "hub-new");
    await expect(page.locator('[data-testid="hub-empty-new"]')).toBeVisible();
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
    expect(fit.doc, `document scrollWidth; past the right edge: ${await pastRight(page)}`).toBeLessThanOrEqual(fit.inner);
    // The Needs pill is the strip's first control: a toggle with a count and no second Needs chip.
    const needs = page.locator(".kb-hub__filters > :first-child");
    await expect(needs).toHaveAttribute("data-testid", "hub-needs-filter");
    await expect(needs).toHaveAttribute("aria-pressed", "false");
    await expect(page.locator('[data-testid="hub-chip"]', { hasText: "Needs you" })).toHaveCount(0);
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

  test("the New session button sits above the bottom tab bar, bottom right, and the last row clears it", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator('[data-testid="hub-row"]').first()).toBeVisible({ timeout: 20_000 });
    const tabbar = page.locator(".kb-tabbar");
    await expect(tabbar).toBeVisible();
    const tb = (await tabbar.boundingBox())!;
    const nb = (await page.locator('[data-testid="hub-new"]').boundingBox())!;
    expect(nb.y + nb.height, "button bottom is above the tab bar top").toBeLessThanOrEqual(tb.y + 0.5);
    expect(nb.x + nb.width, "button is at the right edge, inside the gutter").toBeLessThanOrEqual(360 + 0.5);
    expect(nb.x, "button is on the right half").toBeGreaterThan(180);
    // Scrolled to the end, the last row's bottom is above the New session button's top. The scroll and both edges
    // are one step, so a list that still grows cannot leave the end between them.
    const overlap = () =>
      page.evaluate(() => {
        const els = [document.scrollingElement, ...document.querySelectorAll(".body .view, .kb-hub")];
        for (const el of els) if (el) (el as HTMLElement).scrollTop = (el as HTMLElement).scrollHeight;
        // The last drawn card (a closed Completed group draws none; here the last project has only an ended
        // terminal, so its group is open and that card is the last).
        const drawn = [...document.querySelectorAll('[data-testid="hub-row"]')].filter((el) => el.checkVisibility());
        const button = document.querySelector('[data-testid="hub-new"]')!;
        return drawn[drawn.length - 1].getBoundingClientRect().bottom - button.getBoundingClientRect().top;
      });
    await expect.poll(overlap, { message: "last row clears the New session button" }).toBeLessThanOrEqual(0.5);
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

      // Open and close with the X: history is unchanged. ONE close control: the footer has no Cancel.
      await page.locator('[data-testid="hub-new"]').click();
      await expect(page.locator('[data-testid="launch-dialog"]')).toBeVisible();
      await inViewport(page, "launch-review");
      await inViewport(page, "launch-close");
      const x = (await page.locator('[data-testid="launch-close"]').boundingBox())!;
      expect(x.width, "close width").toBeGreaterThanOrEqual(43.5);
      expect(x.height, "close height").toBeGreaterThanOrEqual(43.5);
      await expect(page.locator('[data-testid="launch-cancel"]')).toHaveCount(0);
      // The harness picker is a two-column grid of 44 px tiles.
      const tiles = await page.locator('[data-testid^="launch-harness-"]').evaluateAll((els) =>
        els.map((e) => {
          const r = e.getBoundingClientRect();
          return { x: Math.round(r.x), y: Math.round(r.y), h: r.height };
        }),
      );
      expect(tiles.length).toBeGreaterThanOrEqual(4);
      for (const t of tiles) expect(t.h, "tile height").toBeGreaterThanOrEqual(43.5);
      expect(tiles[1].y, "second tile shares the first row").toBe(tiles[0].y);
      expect(tiles[1].x, "second tile is in the second column").toBeGreaterThan(tiles[0].x);
      expect(tiles[2].x, "third tile starts the next row").toBe(tiles[0].x);
      await page.locator('[data-testid="launch-close"]').click();
      await expect(page.locator('[data-testid="launch-dialog"]')).toHaveCount(0);
      expect(await page.evaluate(() => history.length)).toBe(before);

      // The older sessions, 12 tall rows: the close X is still on screen without scrolling the sheet.
      await page.locator('[data-testid="hub-new"]').click();
      await page.locator('[data-testid="launch-start-older"]').click();
      await expect(page.locator('[data-testid="launch-resume-row"]')).toHaveCount(12, { timeout: 15_000 });
      await inViewport(page, "launch-close");

      // Pick the 200-char cwd row: the confirm step's footer is in view.
      await page.locator('[data-testid="launch-resume-row"]').first().click();
      await expect(page.locator('[data-testid="launch-confirm-cwd"]')).toContainText("deep-directory-name");
      await inViewport(page, "launch-confirm");
      await inViewport(page, "launch-back");

      // Typed new form with the same long cwd.
      await page.locator('[data-testid="launch-back"]').click();
      await page.locator('[data-testid="launch-resume-back"]').click();
      await page.locator('[data-testid="launch-past-back"]').click();
      await page.locator('[data-testid="launch-cwd"]').fill(LONG_CWD);
      await inViewport(page, "launch-review");
      await page.locator('[data-testid="launch-review"]').click();
      await expect(page.locator('[data-testid="launch-confirm-cwd"]')).toContainText("leaf");
      await inViewport(page, "launch-confirm");
      await page.locator('[data-testid="launch-back"]').click();
      await page.locator('[data-testid="launch-close"]').click();
      await expect(page.locator('[data-testid="launch-dialog"]')).toHaveCount(0);
      expect(await page.evaluate(() => history.length)).toBe(before);
    });
  }
});

// ELSEWHERE - one session outside kb and one helper inside a terminal, as the daemon names them (`place`).
const OUT_SID = "sid-e2e-outside";
const HELPER_SID = "sid-e2e-helper";

function liveRow(sid: string, o: Record<string, unknown> = {}) {
  return {
    session_id: sid,
    harness: "claude",
    holder: "human",
    state: "waiting",
    source: "hook",
    confidence: "observed",
    since_unix: 1760000000,
    since_secs: 10,
    resume: "",
    blocked: false,
    ...o,
  };
}

/** The session outside kb is idle, or asks; the helper works. Call after the fake terminal, whose own answer this replaces. */
async function elsewhere(page: Page, asks: () => boolean): Promise<void> {
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        sessions: [
          liveRow(OUT_SID, {
            place: "outside",
            name: "Synthetic outside session",
            project: "synthetic",
            ...(asks()
              ? { holder: "agent", state: "working", blocked: true, blocked_since_unix: 1760000000, request: { kind: "question", question: "Which synthetic colour?" } }
              : { last_line: "The synthetic work is done." }),
          }),
          liveRow(HELPER_SID, { place: "inside", name: "Synthetic helper", harness: "omp", holder: "agent", state: "working" }),
        ],
      }),
    }),
  );
}

test.describe("ELSEWHERE on a phone", () => {
  for (const vp of VIEWPORTS) {
    test(`${vp.width}x${vp.height}: closed 44 px lines, a question opens its own, and nothing is wider than the page`, async ({ page }) => {
      let asks = false;
      await page.setViewportSize(vp);
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await threeTerms(page);
      await elsewhere(page, () => asks);
      await page.goto(`${BASE}/terminals`);
      const group = page.locator('[data-testid="hub-elsewhere"]');
      const line = group.locator("summary");
      await expect(line).toHaveText("Running outside kb (1)", { timeout: 20_000 });
      await expect(group).not.toHaveAttribute("open", /.*/);
      const helpers = page.locator('[data-testid="hub-helpers"]');
      await expect(helpers.locator("summary")).toHaveText("1 helper inside your terminals");
      for (const s of [line, helpers.locator("summary")]) expect((await s.boundingBox())!.height).toBeGreaterThanOrEqual(44);

      asks = true;
      await page.reload();
      const row = group.locator('[data-testid="elsewhere-row"]');
      await expect(row).toContainText("Which synthetic colour?", { timeout: 20_000 });
      await expect(helpers).not.toHaveAttribute("open", /.*/);
      expect((await row.boundingBox())!.height).toBeGreaterThanOrEqual(44);
      const fit = await page.evaluate(() => ({ inner: window.innerWidth, doc: document.documentElement.scrollWidth }));
      expect(fit.doc, await pastRight(page)).toBeLessThanOrEqual(fit.inner);
      await row.click();
      await expect(page).toHaveURL(new RegExp(`/sessions/${OUT_SID}$`));
    });
  }

  test("the boards are behind the More button", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await threeTerms(page);
    await page.goto(`${BASE}/terminals`);
    await page.locator('[data-testid="hub-menu"]').click();
    await page.locator('[data-testid="hub-boards"]').click();
    await expect(page).toHaveURL(/\/slates$/);
  });
});
