import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";

// X1 — invariant #31: scroll restoration is keyed on the FULL gallery URL
// (path + query), the ContextBar's back arrow must replay that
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
  test("the back arrow replays the exact originating (filtered) gallery URL", async ({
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

// WAYS: a document opened from the results goes back to them, not to the Library.
test.describe("back to the search results", () => {
  const TITLE = "One result of many";
  // invariant:31
  for (const size of [{ width: 1280, height: 720 }, { width: 390, height: 844 }]) {
    test(`the same results at the same place, ${size.width}x${size.height}`, async ({ page }) => {
      await page.setViewportSize(size);
      // Enough results to scroll: the last is the real one, whose document exists; the others are copies of it.
      await page.route(/\/api\/search\?/, async (route) => {
        // The other corpora are asked by themselves and keep their own answer.
        if (new URL(route.request().url()).searchParams.get("scope") === "all") return route.continue();
        const response = await route.fetch();
        const body = await response.json();
        const [first] = body.hits ?? [];
        if (!first) return route.fulfill({ response, json: body });
        const hits = Array.from({ length: 40 }, (_, i) => ({
          ...first,
          id: i === 39 ? first.id : i.toString(16).padStart(12, "0"),
          title: TITLE,
        }));
        return route.fulfill({ response, json: { ...body, hits } });
      });
      const results = `${BASE}/search?q=incident&kb=canon&kind=documents`;
      await page.goto(results);
      const hits = page.locator("#main").getByRole("link", { name: TITLE });
      await expect(hits.first()).toBeVisible({ timeout: 20_000 });
      const at = await page.evaluate(() => location.pathname + location.search);
      const last = hits.last();
      await page.locator(PAGE).evaluate((el) => el.scrollTo(0, el.scrollHeight));
      await expect(last).toBeInViewport();
      const y = await scrollTop(page);
      expect(y).toBeGreaterThan(300);

      await last.click();
      const back = page.locator(".kb-ctxbar__back");
      await expect(back).toBeVisible();
      await expect(back).toHaveAttribute("aria-label", "Back to search results");
      await back.click();
      await page.waitForURL((u) => u.pathname + u.search === at);
      await expect(hits.first()).toBeAttached();
      await expect.poll(async () => Math.abs((await scrollTop(page)) - y), { timeout: 5_000 }).toBeLessThanOrEqual(1);
    });
  }
});
