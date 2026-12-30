import { test, expect, type Page } from "./test";
import { PORT } from "./helpers";

// The filters of the page Search. The canon e2e corpus has no model, so most tests BROWSE (no words, one filter): the
// daemon lists, filters and orders. Canon fixtures used:
//   caps=svg  → exactly the one fullscreen-viz document (1 <svg>)
//   caps=code → several documents with code blocks (≥ 2)

const url = (qs: string) => `http://127.0.0.1:${PORT}/search?${qs}`;
const cards = (page: Page) => page.getByRole("link", { name: /^Open / });
const panel = (page: Page) => page.getByRole("dialog", { name: "Filter" });

async function openFilter(page: Page) {
  await page.locator(".kb-search").getByRole("button", { name: /^Filter/ }).click();
  await expect(panel(page)).toBeVisible();
}
/** Opens a section of the panel; it may be remembered as open. */
async function openSection(page: Page, name: string) {
  const head = panel(page).locator(".kb-disclosure__head", { has: page.getByText(name, { exact: true }) }).first();
  if ((await head.getAttribute("aria-expanded")) !== "true") await head.click();
}

test.describe("faceted search", () => {
  test("without words, a filter lists the documents that have it", async ({ page }) => {
    await page.goto(url("kb=canon&caps=code"));
    await expect(cards(page).first()).toBeVisible();
    await expect(page.getByRole("heading", { name: "In canon" })).toBeVisible();
    expect(await cards(page).count()).toBeGreaterThanOrEqual(2);
  });

  test("a narrower filter returns fewer documents", async ({ page }) => {
    await page.goto(url("kb=canon&caps=code"));
    await expect(cards(page).first()).toBeVisible();
    const codeCount = await cards(page).count();

    await page.goto(url("kb=canon&caps=svg"));
    await expect(cards(page).first()).toBeVisible();
    const svgCount = await cards(page).count();

    // Only fullscreen-viz carries an <svg>; many documents carry code.
    expect(svgCount).toBeLessThan(codeCount);
    expect(svgCount).toBeGreaterThanOrEqual(1);
  });

  test("a choice in the panel writes the address, asks again and leaves the panel open", async ({ page }) => {
    await page.goto(url("kb=canon&kind=documents"));
    await openFilter(page);
    await openSection(page, "More filters");
    await openSection(page, "Contains");
    await panel(page).getByText("Drawings", { exact: true }).click();
    await expect(page).toHaveURL(/caps=svg/);
    await expect(cards(page).first()).toBeVisible();
    await expect(panel(page)).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(panel(page)).toHaveCount(0);
  });

  test("the order is chosen in the panel and named beside the filters", async ({ page }) => {
    await page.goto(url("kb=canon&caps=code&sort=title"));
    await expect(cards(page).first()).toBeVisible();
    await expect(page.getByRole("button", { name: "Remove filter: Order: Title" })).toBeVisible();
    await openFilter(page);
    await openSection(page, "More filters");
    await openSection(page, "Order");
    await panel(page).getByRole("button", { name: "Last changed" }).click();
    await expect(page).toHaveURL(/sort=modified/);
  });

  test("a chip removes its own filter", async ({ page }) => {
    await page.goto(url("kb=canon&caps=code"));
    await expect(cards(page).first()).toBeVisible();
    await page.getByRole("button", { name: "Remove filter: Contains code" }).click();
    await expect(page).not.toHaveURL(/caps=/);
    await expect(cards(page)).toHaveCount(0);
  });

  test("'Clear filter' takes every filter away and keeps the words", async ({ page }) => {
    await page.goto(url("q=incident&mode=keyword&kb=canon&caps=code&read=unread"));
    await expect(page.getByRole("button", { name: "Remove filter: Contains code" })).toBeVisible();
    // Without a result the page offers the same words once more under "nothing".
    await page.getByRole("group", { name: "Filters in force" }).getByRole("button", { name: "Clear filter" }).click();
    await expect(page).not.toHaveURL(/caps=/);
    await expect(page).not.toHaveURL(/read=/);
    await expect(page).toHaveURL(/q=incident/);
  });
});
