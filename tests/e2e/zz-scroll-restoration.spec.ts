import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";

// X1 — invariant #31: scroll restoration is keyed on the FULL gallery URL
// (path + query), the ContextBar "back to recent" button must replay that
// exact URL (not a bare `/?kb=` grid), and restoring a saved offset is a
// bounded per-frame retry. The page scrolls in the shell's `.view`, never in the
// window.
const PAGE = "#main > .view";
const scrollTop = (page: Page) => page.locator(PAGE).evaluate((el) => el.scrollTop);

// The canon corpus has too few artifacts to scroll far: answer its first page with
// 120 rows, copies of a real one.
async function longShelf(page: Page): Promise<void> {
  await page.route(/\/api\/kb\/canon\/docs\?/, async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    const [first] = body.docs;
    const docs = Array.from({ length: 120 }, (_, i) => ({
      ...first,
      id: i.toString(16).padStart(12, "0"),
      title: `Shelf ${i}`,
    }));
    await route.fulfill({ response, json: { ...body, docs, total: docs.length, has_more: false } });
  });
}

test.describe("gallery scroll restoration (X1)", () => {
  // invariant:31
  test("ContextBar 'back to recent' replays the exact originating (filtered) gallery URL", async ({
    page,
  }) => {
    await page.goto(`${BASE}/?kb=canon&folder=pm`);
    const cards = page.getByRole("link", { name: /^Open /});
    await expect(cards.first()).toBeVisible();
    const galleryUrl = await page.evaluate(
      () => location.pathname + location.search,
    );

    await cards.first().click();
    await expect(
      page.getByRole("navigation", { name: "artifact context" }),
    ).toBeVisible();
    await expect(page).not.toHaveURL(galleryUrl);

    // Not the bare `/?kb=canon` grid — the exact filtered URL the reader
    // came from (the sessionStorage scroll slot is keyed on this).
    await page.locator(".kb-ctxbar__back").click();
    await page.waitForURL((u) => u.pathname + u.search === galleryUrl);
  });

  // invariant:31
  test("scrolling the Library draws the rows it reaches, and a reload lands on the same ones", async ({ page }) => {
    await longShelf(page);
    await page.goto(`${BASE}/?kb=canon&folder=pm`);
    await expect(page.getByRole("link", { name: "Open Shelf 0", exact: true })).toBeVisible();
    await expect(page.getByRole("link", { name: "Open Shelf 119", exact: true })).toHaveCount(0);

    await page.locator(PAGE).evaluate((el) => el.scrollTo(0, el.scrollHeight));
    const last = page.getByRole("link", { name: "Open Shelf 119", exact: true });
    await expect(last).toBeInViewport();
    const y = await scrollTop(page);
    expect(y).toBeGreaterThan(1000);

    // The offset is saved on the way out and put back once the list is tall enough.
    await page.reload();
    await expect.poll(async () => Math.abs((await scrollTop(page)) - y), { timeout: 5_000 }).toBeLessThanOrEqual(1);
    await expect(last).toBeInViewport();
  });
});
