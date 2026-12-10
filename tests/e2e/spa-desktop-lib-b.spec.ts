import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";

// DKLIBB (DK-LIB-B) - the kb Search page on a desktop: a one-row bar with the meta line in its lead, a
// query field with a clear X, Saved and Recent as badged icon buttons, the saved search named INLINE (no
// browser dialog) and a results column that grows to 1100 px. The phone guard case pins that a 390 px
// viewport keeps its own markup.

const URL_BROWSE = `${BASE}/search?kb=canon&caps=code`;
const URL_QUERY = `${BASE}/search?kb=canon&q=canon&mode=keyword`;

test.beforeEach(({ browserName }) => {
  test.skip(browserName !== "chromium", "desktop search is Chromium only");
});

async function dialogs(page: Page): Promise<string[]> {
  const seen: string[] = [];
  page.on("dialog", (d) => {
    seen.push(d.message());
    void d.dismiss();
  });
  return seen;
}

test.describe("desktop", () => {
  test.use({ viewport: { width: 1280, height: 800 }, hasTouch: false });

  for (const width of [1280, 1440]) {
    test(`the bar is one row at ${width} with one .kb-search__meta in its lead`, async ({ page }) => {
      await page.setViewportSize({ width, height: 900 });
      await page.goto(URL_BROWSE);
      const bar = page.locator("[data-kb-viewbar]");
      await expect(bar).toBeVisible();
      await expect(page.locator(".kb-search-card").first()).toBeVisible();
      await expect(page.locator(".kb-search__meta")).toHaveCount(1);
      await expect(bar.locator(".kb-viewbar__lead .kb-search__meta")).toBeVisible();
      // Every control sits on the same row: no two controls differ in their vertical centre by a line.
      const centres = await bar.locator("button, select").evaluateAll((els) =>
        els.map((e) => {
          const r = e.getBoundingClientRect();
          return r.top + r.height / 2;
        }),
      );
      expect(centres.length).toBeGreaterThan(3);
      expect(Math.max(...centres) - Math.min(...centres)).toBeLessThan(12);
      expect(await bar.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
      // The legends are not painted but stay for assistive tech.
      const legend = bar.locator("legend").first();
      await expect(legend).toBeAttached();
      expect((await legend.boundingBox())!.width).toBeLessThanOrEqual(1.5);
    });
  }

  test("the clear X shows with text and empties the query and the URL", async ({ page }) => {
    await page.goto(URL_QUERY);
    const input = page.locator(".kb-search__input");
    await expect(input).toHaveValue("canon");
    await page.getByRole("button", { name: "clear search" }).click();
    await expect(input).toHaveValue("");
    await expect(input).toBeFocused();
    await expect.poll(() => new URL(page.url()).searchParams.get("q")).toBeNull();
    await expect(page.getByRole("button", { name: "clear search" })).toHaveCount(0);
  });

  test("Saved and Recent are two icon buttons; '+ save current' asks inline and shows no browser dialog", async ({ page }) => {
    const seen = await dialogs(page);
    await page.goto(URL_QUERY);
    const saved = page.getByRole("button", { name: "Saved searches" });
    await expect(saved).toBeVisible();
    await expect(page.getByRole("button", { name: "Recent searches" })).toBeVisible();
    await expect(page.locator(".kb-search-saved__btn")).toHaveCount(1);
    await expect(page.locator(".kb-search-saved__btn")).toContainText("Saved · Recent");
    await saved.click();
    await expect(saved).toHaveAttribute("aria-expanded", "true");
    await page.getByRole("button", { name: "+ save current" }).click();
    const field = page.getByRole("textbox", { name: "Save this search as" });
    await expect(field).toBeFocused();
    await field.fill("lib-b probe");
    await field.press("Enter");
    await expect(field).toHaveCount(0);
    await expect(page.locator(".kb-search-saved__apply", { hasText: "lib-b probe" })).toBeVisible();
    expect(seen).toEqual([]);
    // tidy: the saved search is browser-local plus the e2e daemon's store
    await page.getByRole("button", { name: "delete lib-b probe" }).click();
  });

  test("the results column is as wide as 1100 px allows while the control rows keep their measure", async ({ page }) => {
    await page.setViewportSize({ width: 1920, height: 1080 });
    await page.goto(URL_BROWSE);
    await expect(page.locator(".kb-search-card").first()).toBeVisible();
    const m = await page.evaluate(() => {
      const w = (sel: string) => document.querySelector(sel)!.getBoundingClientRect().width;
      return {
        maxWidth: getComputedStyle(document.querySelector(".kb-search__main")!).maxWidth,
        main: w(".kb-search__main"),
        card: w(".kb-search-card"),
        topbar: w(".kb-search__topbar"),
      };
    });
    expect(m.maxWidth).toBe("1100px");
    expect(m.main).toBeGreaterThan(1000);
    expect(m.card).toBeGreaterThan(m.topbar);
    expect(m.topbar).toBeLessThanOrEqual(920);
  });

  test("j and k still move the result cursor and Ctrl-K still opens the palette", async ({ page }) => {
    await page.goto(URL_BROWSE);
    await expect(page.locator(".kb-search-card").first()).toBeVisible();
    await page.locator("body").click({ position: { x: 5, y: 300 } });
    await page.keyboard.press("j");
    await expect(page.locator('[data-kb-cursor="true"]')).toHaveCount(1);
    await page.keyboard.press("Control+k");
    await expect(page.getByRole("dialog", { name: "search" })).toBeVisible();
  });
});

test.describe("phone guard (390 px)", () => {
  test.use({ viewport: { width: 390, height: 760 }, hasTouch: true, isMobile: true });

  test("keeps the phone markup: no clear X, one Saved button, no Recent button, no legends row", async ({ page }) => {
    await page.goto(URL_QUERY);
    await expect(page.locator(".kb-search__input")).toBeVisible();
    await expect(page.getByRole("button", { name: "clear search" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Recent searches", exact: true })).toHaveCount(0);
    await expect(page.locator(".kb-search-saved__btn")).toHaveCount(1);
    await expect(page.getByRole("button", { name: "saved and recent searches" })).toBeVisible();
    expect(await page.locator(".kb-search__main").evaluate((el) => getComputedStyle(el).maxWidth)).not.toBe("1100px");
  });
});
