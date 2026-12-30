import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { seedManyTags } from "./fixtures/desk-fixtures";

// The desktop Library: one row of tools over the documents, the card action cluster that follows the keyboard, the
// sections of the Filter panel. Fine pointer, 1280x720 (the probe's reference size). The pointer is never moved in the keyboard
// tests: the mouse stays at its initial position, away from every card.
test.use({ viewport: { width: 1280, height: 720 } });

const FOLDER = `${BASE}/?kb=canon&folder=pm`;
const CARDS = `${FOLDER}&view=grid`;

const opacity = (l: Locator) => l.evaluate((el) => Number(getComputedStyle(el).opacity));

async function cardsReady(page: Page): Promise<void> {
  await expect(page.locator(".kb-card").nth(1)).toBeVisible();
}

test.describe("Library card action cluster (keyboard)", () => {
  test("the roving-cursor card shows its cluster with no pointer move; the other cards keep theirs hidden", async ({ page }) => {
    await page.goto(CARDS);
    await cardsReady(page);
    const cluster = page.locator(".kb-card__actions");
    // nothing is hovered, focused or under the cursor yet: every cluster is transparent
    for (const c of await cluster.all()) expect(await opacity(c)).toBe(0);

    // j moves the roving cursor onto a card (the first press puts it on the first card in sight)
    for (let i = 0; i < 4 && (await page.locator('[data-kb-cursor="true"]').count()) === 0; i++) {
      await page.keyboard.press("j");
    }
    const cursor = page.locator('[data-kb-cursor="true"]');
    await expect(cursor).toHaveCount(1);
    await expect.poll(() => opacity(cursor.locator(".kb-card__actions"))).toBe(1);
    // the three actions are all there, in the one cluster
    await expect(cursor.locator(".kb-card__actions .kb-card__action")).toHaveCount(3);
    // a card that is not the cursor stays hidden
    const others = page.locator('[role="listitem"]:not([data-kb-cursor]) .kb-card__actions');
    expect(await others.count()).toBeGreaterThan(0);
    expect(await opacity(others.first())).toBe(0);
  });

  test("Tab into a card reveals its cluster through focus-within", async ({ page }) => {
    await page.goto(CARDS);
    await cardsReady(page);
    const first = page.locator(".kb-card").first();
    await first.locator(".kb-card__link").focus();
    await expect.poll(() => opacity(first.locator(".kb-card__actions"))).toBe(1);
    // the actions stand before the link, and stay tab stops while transparent: Shift+Tab reaches them
    await page.keyboard.press("Shift+Tab");
    await expect(first.locator(".kb-card__action:focus")).toHaveCount(1);
    await expect.poll(() => opacity(first.locator(".kb-card__actions"))).toBe(1);
    // the grid is ONE tab stop: Tab from the link leaves it instead of walking every card
    await first.locator(".kb-card__link").focus();
    await page.keyboard.press("Tab");
    await expect(page.locator(".virtual-grid :focus")).toHaveCount(0);
    // the first card, now unfocused and unhovered, is quiet again
    await expect.poll(() => opacity(first.locator(".kb-card__actions"))).toBe(0);
  });

  test("the eye says what it does: it opens the artifact in the reader", async ({ page }) => {
    await page.goto(CARDS);
    await cardsReady(page);
    const first = page.locator(".kb-card").first();
    const eye = first.locator(".kb-card__peek");
    await expect(eye).toHaveAttribute("aria-label", /^Open .* in the reader$/);
    await expect(eye).not.toHaveAttribute("title", /preview/i);
    await first.hover();
    await eye.click();
    await expect(page).toHaveURL(/\/a\/canon\//);
  });
});

test.describe("Library tools (1280x720)", () => {
  test("one row, the same in five measurements, with the path of the folder at its left", async ({ page }) => {
    await page.goto(FOLDER);
    await expect(page.locator(".kb-pagehead__meta")).toContainText(/\d+ documents/);
    const tools = page.locator(".kb-lib__tools");
    await expect(tools.locator(".gallery-crumbs .gallery-h1-accent")).toHaveText("pm");
    const measure = () =>
      tools.evaluate(
        (el) =>
          new Promise<{ h: number; offRow: number }>((resolve) => {
            // one animation frame later, so a layout that is still settling has settled
            requestAnimationFrame(() =>
              requestAnimationFrame(() => {
                const r = el.getBoundingClientRect();
                const mid = r.top + r.height / 2;
                const offRow = Array.from(el.children).filter((c) => {
                  const b = c.getBoundingClientRect();
                  return !(b.top <= mid && b.bottom >= mid);
                }).length;
                resolve({ h: Math.round(r.height), offRow });
              }),
            );
          }),
      );
    const seen: { h: number; offRow: number }[] = [];
    for (let i = 0; i < 5; i++) seen.push(await measure());
    expect(new Set(seen.map((x) => x.h)).size, JSON.stringify(seen)).toBe(1);
    expect(seen[0].offRow).toBe(0);
  });

  test("the verbs of the folder are behind the Library's own '...'", async ({ page }) => {
    await page.goto(FOLDER);
    await expect(page.locator('[data-kb-act="folder-exact"]')).toHaveCount(0);
    await page.locator(".kb-lib__head").getByRole("button", { name: "More", exact: true }).click();
    for (const act of ["notes", "folder-exact", "rename-folder", "folder-zip", "folder-ebook"]) {
      await expect(page.locator(`[role="menu"] [data-kb-act="${act}"]`)).toBeVisible();
    }
    await page.locator('[role="menu"] [data-kb-act="folder-exact"]').click();
    await expect(page).toHaveURL(/folder_exact=1/);
  });

  test("a document can be downloaded from its row, and the row opens it", async ({ page }) => {
    await page.goto(FOLDER);
    const row = page.locator(".kb-lib__row").first();
    await row.getByRole("button", { name: /^More for / }).click();
    const download = page.waitForEvent("download");
    await page.getByRole("menuitem", { name: "Download" }).click();
    expect((await download).suggestedFilename()).toMatch(/\.html$/);
    await expect(page).not.toHaveURL(/\/a\/canon\//);
    await row.getByRole("link").click();
    await expect(page).toHaveURL(/\/a\/canon\/pm\//);
  });

  test("Compact rows makes the rows lower, and is remembered", async ({ page }) => {
    await page.goto(FOLDER);
    const height = () => page.locator(".kb-lib__row").first().evaluate((el) => Math.round(el.getBoundingClientRect().height));
    await expect.poll(height).toBe(56);
    await page.getByRole("button", { name: "View", exact: true }).click();
    // The daemon keeps a copy, written a moment later: let it land before leaving, or a reload may read the old one.
    const saved = (density: string) => page.waitForResponse((r) => r.request().method() === "PATCH" && r.request().postData()?.includes(density) === true);
    const compact = saved("compact");
    await page.getByRole("checkbox", { name: "Compact rows" }).check();
    await compact;
    await expect.poll(height).toBe(36);
    await page.reload();
    await expect.poll(height).toBe(36);
    // Back to what it was, for the specs after this.
    await page.getByRole("button", { name: "View", exact: true }).click();
    const comfy = saved("comfy");
    await page.getByRole("checkbox", { name: "Compact rows" }).uncheck();
    await comfy;
  });
});

test.describe("Library filters (1280x720)", () => {
  const openFilters = (page: Page) => page.getByRole("button", { name: "Filter", exact: true }).click();
  const head = (page: Page, t: string) => page.locator(".kb-side .kb-disclosure__head", { hasText: t }).first();

  test("Folder is open and Tags closed, and a section's state survives a reload", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await openFilters(page);
    await expect(head(page, "Folder")).toHaveAttribute("aria-expanded", "true");
    await expect(head(page, "Tags")).toHaveAttribute("aria-expanded", "false");
    await head(page, "Tags").click();
    await page.reload();
    await openFilters(page);
    await expect(head(page, "Tags")).toHaveAttribute("aria-expanded", "true");
  });

  test("with 60 tags the list is capped at 12 and the panel stays inside a 720 px window", async ({ page }) => {
    await seedManyTags(page, 60);
    await page.goto(`${BASE}/?kb=canon`);
    await openFilters(page);
    await head(page, "Tags").click();
    // tag rows only: the seeded facets also draw (closed) category rows, whose dot is `--none`
    const rows = page.locator(".kb-side .kb-side__row:has(.kb-side__dot:not(.kb-side__dot--none))");
    await expect(rows).toHaveCount(12);
    await expect(page.locator(".kb-side__more")).toHaveText("48 more");
    const box = (await page.getByRole("dialog", { name: "Filter" }).boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(1280);
    expect(box.y + box.height).toBeLessThanOrEqual(720);
    await page.locator(".kb-side__more").click();
    await expect(page.locator(".kb-side__more")).toHaveCount(0);
  });
});
