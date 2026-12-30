import { test, expect } from "./test";
import { BASE } from "./helpers";

// The Front Page is one of the Library's views (`?view=press`): it draws the
// same documents as the list, and the opening page does not carry it.

const FP = '[data-testid="frontpage"]';

test.describe("front page view", () => {
  test("shows the masthead of the corpus, and the Library opens without it", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&view=press`);
    const edition = page.locator(FP);
    await expect(edition).toBeVisible();
    await expect(edition.getByRole("heading", { name: "canon" })).toBeVisible();
    await expect(edition.locator("time")).toBeVisible();
    await expect(edition.getByTestId("frontpage-edition")).toContainText(/artifacts?/);
    await page.goto(`${BASE}/?kb=canon`);
    await expect(page.getByTestId("library-groups")).toBeVisible();
    await expect(page.locator(FP)).toHaveCount(0);
    await page.goBack();
    await expect(edition).toBeVisible();
  });

  test("is chosen in the View panel", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await page.getByRole("button", { name: "View", exact: true }).click();
    await page.getByRole("button", { name: "More views" }).click();
    await page.getByRole("button", { name: "Front page", exact: true }).click();
    await expect(page).toHaveURL(/view=press/);
    await expect(page.locator(FP)).toBeVisible();
  });
});

// OL IDEA5 -- "Since you left": the project-axis strip. A fresh browser
// context has no visit record, so no other spec here ever sees it.
const VISIT_CANON = "kb:frontpage:visit:canon";
const STRIP = '[data-testid="since-you-left"]';

test.describe("front page since-you-left strip", () => {
  test("since strip lists a slate post made after the last visit", async ({ page, request }) => {
    const nowS = Math.floor(Date.now() / 1000);
    await page.addInitScript(
      ([key, last]) => {
        if (!localStorage.getItem(key as string)) {
          localStorage.setItem(key as string, JSON.stringify({ last, prev: null }));
        }
      },
      [VISIT_CANON, nowS - 3600],
    );
    const slug = `e2e-since-${Math.random().toString(36).slice(2, 8)}`;
    const line = `since strip handoff ${slug}`;
    const r = await request.post(`${BASE}/api/slates/${slug}/posts`, {
      data: {
        kind: "hand",
        line,
        subject: `e2e/${slug}`,
        prov: { harness: "claude", origin: "agent", session_id: `e2e-${slug}` },
      },
      headers: { "Content-Type": "application/json" },
    });
    expect(r.status()).toBe(201);

    await page.goto(`${BASE}/?kb=canon&view=press`);
    const strip = page.locator(STRIP);
    await expect(strip).toBeVisible();
    await expect(strip).toContainText(slug);
    await expect(strip).toContainText(line);
    await expect(strip.getByRole("link", { name: "Corpus activity since then" })).toBeVisible();

    // No horizontal overflow at a phone width.
    await page.setViewportSize({ width: 390, height: 844 });
    const fits = await strip.evaluate((el) => el.scrollWidth <= el.clientWidth);
    expect(fits).toBe(true);
  });

  test("no strip on a first visit", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&view=press`);
    await expect(page.locator(FP)).toBeVisible();
    await expect(page.locator(STRIP)).toHaveCount(0);
  });
});
