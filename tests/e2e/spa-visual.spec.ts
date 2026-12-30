import { existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { admitted, stubWorklog } from "./fixtures/worklog";

// OL F3 -- visual baselines for the two surfaces most affected by the type /
// spacing / radius token sweep: the gallery and one artifact reader page, at
// 1440x900, dark and light. Goldens are generated on CI (the reference
// renderer) with `workflow_dispatch update_snapshots=true`; see
// playwright.config.ts for the screenshot path template and tolerance.
//
// The corpus is the fixed canon fixture set. Anything that depends on the
// clock (card ages, "new" dots, daemon status, relative times) is masked so the
// goldens only move when styling moves.

test.use({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" });

// OL F2 -- the theme swap (hand-written palette -> generated kb-classic) must
// not move a pixel beyond rounding. Tighter than the config-wide 0.02.
const MAX_DIFF = 0.01;

const MASKS = [
  ".kb-card__age",
  ".kb-card__new",
  "time",
  // Daemon-status indicator in the Spine: idle/active/warn follows whatever
  // the earlier specs left behind.
  ".kb-statusind",
  // Bottom-right StatusPill: mounted only while it has something to show, so
  // it comes and goes between runs.
  ".pill-container",
];

// Clock- and visit-dependent text (timestamps in the passport, "active 4s",
// visit counts) is masked by content so the goldens only move with styling.
function textMasks(page: Page) {
  return [
    page.getByText(/\d{4}-\d{2}-\d{2}/),
    page.getByText(/active \d+\w+ .* visit/),
    page.getByText(/\b\d+ visits?\b/),
  ];
}

// The panel's Reading part shows this browser's reading
// progress, which earlier specs leave in varying states; the "stopped at"
// line even changes how many lines the column takes. Hide it
// outright rather than mask, so nothing below them shifts.
const HIDE_READING_STATE = `
  [data-testid="rail-reading"] { display: none !important; }
`;

// About a document: the day it changed, and tags that start with the name of this run's own folder.
const PANEL_MASKS = [".kb-pinsp__passport-line", ".kb-pinsp__tags"];

async function setTheme(page: Page, theme: "dark" | "light") {
  await page.addInitScript((t) => {
    localStorage.setItem("kb:prefs", JSON.stringify({ theme: t }));
  }, theme);
}

async function settle(page: Page) {
  // Not "networkidle": the SPA keeps an SSE stream open, so the network never
  // idles. Fonts loaded + two animation frames + a short beat is the settle.
  await page.evaluate(() => document.fonts.ready);
  await page.evaluate(
    () => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))),
  );
  await page.waitForTimeout(500);
}

for (const theme of ["dark", "light"] as const) {
  test.describe(`spa visual (${theme})`, () => {
    test("gallery", async ({ page }) => {
      await setTheme(page, theme);
      // The static pm/ fixture folder, title-sorted: other specs add timestamped
      // capture docs to the kb root, which would make the full gallery drift.
      await page.goto(`${BASE}/?kb=canon&folder=pm&sort=title&dir=asc&view=grid`);
      await expect(page.locator(".kb-card").first()).toBeVisible();
      await settle(page);
      await expect(page).toHaveScreenshot(`gallery-${theme}.png`, {
        maxDiffPixelRatio: MAX_DIFF,
        mask: [...MASKS.map((s) => page.locator(s)), ...textMasks(page)],
      });
    });

    // OL L3 -- the Front page view. The edition's content moves with the clock
    // and with whatever earlier specs captured into the kb, so the stories and
    // the edition line are masked; what the golden pins is the masthead and
    // the frame.
    test("front page", async ({ page }) => {
      await setTheme(page, theme);
      await page.goto(`${BASE}/?kb=canon&view=press`);
      await expect(page.locator('[data-testid="frontpage"]')).toBeVisible();
      // The side column is there only when earlier specs left something to cover.
      await page.addStyleTag({ content: ".kb-fp__coverage { display: none !important; }" });
      await settle(page);
      await expect(page).toHaveScreenshot(`frontpage-${theme}.png`, {
        maxDiffPixelRatio: MAX_DIFF,
        mask: [
          ...MASKS.map((s) => page.locator(s)),
          ...textMasks(page),
          page.locator(".kb-fp__dateline"),
          page.locator(".kb-fp__main"),
        ],
      });
    });

    test("artifact reader", async ({ page }) => {
      await setTheme(page, theme);
      await page.goto(`${BASE}/a/canon/kitchen-sink.html`);
      await expect(page.locator("iframe").first()).toBeVisible();
      await page.addStyleTag({ content: HIDE_READING_STATE });
      await settle(page);
      await expect(page).toHaveScreenshot(`reader-${theme}.png`, {
        maxDiffPixelRatio: MAX_DIFF,
        mask: [...MASKS.map((s) => page.locator(s)), ...textMasks(page), page.locator("iframe"), ...PANEL_MASKS.map((s) => page.locator(s))],
      });
    });
  });
}

// OL L6 -- the same three surfaces on a phone (390x844, touch): the Front page
// view, the cards of a folder, and the reader. Same masks as
// the desktop shots; the reader keeps its one-strip chrome and bottom sheet.
test.describe("spa visual (mobile)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  for (const theme of ["dark", "light"] as const) {
    test(`front page ${theme}`, async ({ page }) => {
      await setTheme(page, theme);
      await page.goto(`${BASE}/?kb=canon&view=press`);
      await expect(page.locator('[data-testid="frontpage"]')).toBeVisible();
      await settle(page);
      await expect(page).toHaveScreenshot(`m-frontpage-${theme}.png`, {
        maxDiffPixelRatio: MAX_DIFF,
        mask: [
          ...MASKS.map((s) => page.locator(s)),
          ...textMasks(page),
          page.locator(".kb-fp__dateline"),
          page.locator(".kb-fp__main"),
          page.locator(".kb-fp__coverage"),
        ],
      });
    });

    test(`shelf ${theme}`, async ({ page }) => {
      await setTheme(page, theme);
      await page.goto(`${BASE}/?kb=canon&folder=pm&sort=title&dir=asc&view=grid`);
      await expect(page.locator(".kb-card").first()).toBeVisible();
      await settle(page);
      await expect(page).toHaveScreenshot(`m-gallery-${theme}.png`, {
        maxDiffPixelRatio: MAX_DIFF,
        mask: [...MASKS.map((s) => page.locator(s)), ...textMasks(page)],
      });
    });

    test(`reader ${theme}`, async ({ page }) => {
      await setTheme(page, theme);
      await page.goto(`${BASE}/a/canon/kitchen-sink.html`);
      await expect(page.locator("iframe").first()).toBeVisible();
      await page.addStyleTag({ content: HIDE_READING_STATE });
      await settle(page);
      await expect(page).toHaveScreenshot(`m-reader-${theme}.png`, {
        maxDiffPixelRatio: MAX_DIFF,
        mask: [...MASKS.map((s) => page.locator(s)), ...textMasks(page), page.locator("iframe")],
      });
    });
  }
});

// WAYS -- one session's page, on a computer and on a phone. The session is seeded, its times are from the
// transcript (fixed, UTC in CI), and the terminal tier is answered as admitted so "Go on" is drawn.
async function openSessionPage(page: Page, theme: "dark" | "light") {
  const sid = "spec-visual-session-0001";
  await setTheme(page, theme);
  await page.route("**/api/identity*", async (route) => {
    const response = await route.fetch();
    await route.fulfill({ response, json: { ...(await response.json()), terminal_admitted: true } });
  });
  await page.route("**/api/terms", (route) => route.fulfill({ json: { terms: [] } }));
  await page.route("**/api/sessions/live-status", (route) => route.fulfill({ json: { sessions: [] } }));
  // A file as the capture hook writes it: the start is read from its name. A posted one would start at the time of
  // the run, and the picture would be another one every day.
  const lines = [
    { type: "user", timestamp: "2026-07-01T09:00:00Z", cwd: "/proj/ways", gitBranch: "main", promptSource: "typed", message: { role: "user", content: "Make the widget blue" } },
    { type: "assistant", timestamp: "2026-07-01T09:05:00Z", message: { role: "assistant", content: [{ type: "text", text: "The widget is blue." }] } },
  ];
  const corpus = process.env.KB_E2E_MEM_CORPUS;
  expect(corpus, "KB_E2E_MEM_CORPUS must be set").toBeTruthy();
  const file = join(corpus as string, `session-20260701T090000Z-${sid}.html`);
  if (!existsSync(file)) {
    writeFileSync(
      file,
      `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title>Session transcript 20260701T090000Z</title><meta name="kb-category" content="memory-session"><meta name="kb-session" content="${sid}"></head><body><h1>Session transcript 20260701T090000Z</h1><pre>${lines.map((l) => JSON.stringify(l)).join("\n")}</pre></body></html>`,
    );
  }
  await expect.poll(async () => (await page.request.get(`${BASE}/api/sessions/${sid}/card`)).ok(), { timeout: 20_000 }).toBe(true);
  await page.goto(`${BASE}/sessions/${sid}`);
  await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 20_000 });
  await expect(page.locator('[data-testid="session-checks"]')).toBeAttached();
  await expect(page.locator("body")).toContainText(/started\s+Jul 1, /);
  await settle(page);
}

for (const [prefix, viewport] of [
  ["session", { width: 1280, height: 720 }],
  ["m-session", { width: 390, height: 844 }],
] as const) {
  test.describe(`session page visual (${prefix})`, () => {
    test.use({ viewport, hasTouch: prefix === "m-session" });
    for (const theme of ["dark", "light"] as const) {
      test(theme, async ({ page }) => {
        await openSessionPage(page, theme);
        await expect(page).toHaveScreenshot(`${prefix}-${theme}.png`, {
          maxDiffPixelRatio: MAX_DIFF,
          mask: MASKS.map((s) => page.locator(s)),
        });
      });
    }
  });
}

// The Worklog on its two lengths, on a computer and on a phone: a week of made-up work under a fixed clock.
for (const [prefix, viewport] of [
  ["worklog", { width: 1280, height: 720 }],
  ["m-worklog", { width: 390, height: 844 }],
] as const) {
  test.describe(`worklog visual (${prefix})`, () => {
    test.use({ viewport, hasTouch: prefix === "m-worklog" });
    for (const theme of ["dark", "light"] as const) {
      for (const [name, path] of [
        ["week", "/sessions"],
        ["day", "/sessions?days=1"],
      ] as const) {
        test(`${name} ${theme}`, async ({ page }) => {
          await setTheme(page, theme);
          await admitted(page);
          await stubWorklog(page);
          await page.goto(`${BASE}${path}`);
          await expect(page.locator('[data-testid="worklog-row"]').first()).toBeVisible({ timeout: 20_000 });
          await settle(page);
          await expect(page).toHaveScreenshot(`${prefix}-${name}-${theme}.png`, {
            maxDiffPixelRatio: MAX_DIFF,
            mask: MASKS.map((s) => page.locator(s)),
          });
        });
      }
    }
  });
}
