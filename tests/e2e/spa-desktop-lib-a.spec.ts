import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { seedManyTags } from "./fixtures/desk-fixtures";

// DK-LIB-A - the desktop Library: ONE quiet bar, the card action cluster that follows the keyboard, the rail's
// sections. Fine pointer, 1280x720 (the probe's reference size). The pointer is never moved in the keyboard
// tests: the mouse stays at its initial position, away from every card.
test.use({ viewport: { width: 1280, height: 720 } });

const FOLDER = `${BASE}/?kb=canon&folder=pm`;

const opacity = (l: Locator) => l.evaluate((el) => Number(getComputedStyle(el).opacity));

async function cardsReady(page: Page): Promise<void> {
  await expect(page.locator(".kb-card").nth(1)).toBeVisible();
}

test.describe("Library card action cluster (keyboard)", () => {
  test("the roving-cursor card shows its cluster with no pointer move; the other cards keep theirs hidden", async ({ page }) => {
    await page.goto(FOLDER);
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
    await page.goto(FOLDER);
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
    await page.goto(FOLDER);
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

test.describe("Library bar (1280x720)", () => {
  test("one row with a folder filter, stable across repeated measurements once the count has appeared", async ({ page }) => {
    await page.goto(FOLDER);
    const count = page.locator(".kb-gallery-viewbar .kb-viewbar__count");
    await expect(count).toContainText("match");
    await expect(count).not.toContainText("ms");
    const bar = page.locator(".kb-gallery-viewbar [data-kb-viewbar]");
    const measure = () =>
      bar.evaluate(
        (el) =>
          new Promise<{ h: number; offRow: number }>((resolve) => {
            // one animation frame later, so a layout that is still settling has settled
            requestAnimationFrame(() =>
              requestAnimationFrame(() => {
                const r = el.getBoundingClientRect();
                const mid = r.top + r.height / 2;
                // one row: the lead and the clusters both straddle the bar's own centre line; a wrapped
                // second row would put one of them wholly below it
                const offRow = Array.from(el.querySelectorAll<HTMLElement>(".kb-viewbar__lead, .kb-viewbar__clusters")).filter((c) => {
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
    expect(new Set(seen.map((s) => s.h)).size, JSON.stringify(seen)).toBe(1);
    expect(seen[0].h).toBeLessThanOrEqual(40);
    expect(seen[0].offRow).toBe(0);
  });

  test("quiet: the legends are not painted, the breadcrumb is in the lead, the verbs are where the unit says", async ({ page }) => {
    await page.goto(FOLDER);
    const bar = page.locator(".kb-gallery-viewbar [data-kb-viewbar]");
    await expect(bar).toBeVisible();
    for (const l of await bar.locator(".kb-viewbar__legend").all()) {
      const b = (await l.boundingBox())!;
      expect(b.width).toBeLessThanOrEqual(1);
    }
    await expect(bar.locator(".kb-viewbar__lead .gallery-crumbs .gallery-h1-accent")).toHaveText("pm");
    await expect(bar.locator('[data-kb-act="folder-exact"]')).toBeVisible();
    await expect(bar.locator('[data-kb-act="rename-folder"]')).toHaveCount(0);
    await bar.locator("[data-kb-viewbar-more]").click();
    await expect(page.locator('[role="menu"] [data-kb-act="rename-folder"]')).toBeVisible();
    await expect(page.locator('[role="menu"] [data-kb-act="folder-zip"]')).toBeVisible();
    await expect(page.locator('[role="menu"] [data-kb-act="folder-ebook"]')).toBeVisible();
  });

  test("the sort arrow flips ?dir=, and Density is an icon that names its state", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    const dir = page.locator(".sort-control__dir");
    await expect(dir).toBeVisible();
    await dir.click();
    await expect(page).toHaveURL(/dir=asc/);
    const density = page.locator('[data-kb-viewbar-control="density"]');
    await expect(density).toHaveAttribute("title", /^Density: /);
    const before = await density.getAttribute("title");
    await density.click();
    await expect(density).not.toHaveAttribute("title", before!);
  });
});

test.describe("Library rail (1280x720)", () => {
  test("Tags and Folders are open, the other sections closed, and a section's state survives a reload", async ({ page }) => {
    await page.goto(FOLDER);
    const head = (t: string) => page.locator(".kb-side .kb-disclosure__head", { hasText: t }).first();
    await expect(head("Tags")).toHaveAttribute("aria-expanded", "true");
    await expect(head("Folders")).toHaveAttribute("aria-expanded", "true");
    await expect(head("Capabilities")).toHaveAttribute("aria-expanded", "false");
    await expect(head("Reading")).toHaveAttribute("aria-expanded", "false");
    await head("Capabilities").click();
    await expect(head("Capabilities")).toHaveAttribute("aria-expanded", "true");
    await page.reload();
    await expect(head("Capabilities")).toHaveAttribute("aria-expanded", "true");
    // restore for later specs on this daemon
    await head("Capabilities").click();
    await expect(head("Capabilities")).toHaveAttribute("aria-expanded", "false");
  });

  test("with 60 tags the tag list is capped at 12 and the Folders head stays inside a 720 px viewport", async ({ page }) => {
    await seedManyTags(page, 60);
    await page.goto(`${BASE}/?kb=canon`);
    // tag rows only: the seeded facets also draw (closed) category rows, whose dot is `--none`
    const rows = page.locator(".kb-side .kb-side__row:has(.kb-side__dot:not(.kb-side__dot--none))");
    await expect(rows.first()).toBeVisible();
    await expect(rows).toHaveCount(12);
    await expect(page.locator(".kb-side__more")).toHaveText("48 more");
    const folders = page.locator(".kb-side .kb-disclosure__head", { hasText: "Folders" }).first();
    const box = (await folders.boundingBox())!;
    expect(box.y + box.height).toBeLessThanOrEqual(720);
    await page.locator(".kb-side__more").click();
    await expect(page.locator(".kb-side__more")).toHaveCount(0);
  });
});
