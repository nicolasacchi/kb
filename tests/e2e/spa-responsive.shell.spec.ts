import { test, expect } from "@playwright/test";
import { BASE } from "./helpers";
import { expectNoHorizontalScroll, seedHeaderPills, unseedHeaderPills, type HeaderSeed } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - split out of spa-responsive.spec.ts (a pure move: same titles, same assertions) so
// the phone units that own the shell (Spine, tab bar, drawers) edit a file of their own. See spa-responsive.spec.ts for the
// selector guide of the whole group.

const base = () => BASE;

test.describe("mobile layout", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  let seeded: HeaderSeed | null = null;

  test.beforeAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    seeded = await seedHeaderPills(request);
    await request.dispose();
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    await unseedHeaderPills(request, seeded);
    await request.dispose();
  });

  test("gallery: compact header, rail hidden, drawer absent, no x-overflow", async ({
    page,
  }) => {
    await page.goto(`${base()}/`);
    await expect(page.locator(".kb-selector-wrap .kb-ws")).toBeVisible();
    await expect(page.locator("[data-kb-spine-menu]")).toBeVisible();
    await expect(page.locator(".kb-head .kb-doors")).toBeHidden();
    // W3 — the seeded comment + anchor guarantee both pills RENDER (attached:
    // proves the ["inbox"]/["anchors"] queries resolved with a count) and the
    // ≤860px CSS hides them (hidden: they'd otherwise overflow 390px by ~48px;
    // a bare toBeHidden would pass vacuously on a not-yet-fetched pill).
    await expect(page.locator(".kb-head .kb-inbox")).toBeAttached();
    await expect(page.locator(".kb-head .kb-inbox")).toBeHidden();
    await expect(page.locator(".kb-head .kb-anchor")).toBeAttached();
    await expect(page.locator(".kb-head .kb-anchor")).toBeHidden();
    await expect(page.locator(".body--with-rail > .kb-side")).toBeHidden();
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
    await expectNoHorizontalScroll(page);
  });

  test("hamburger opens the drawer; a filter tap keeps it open", async ({
    page,
  }) => {
    await page.goto(`${base()}/`);
    await page.locator("[data-kb-spine-menu]").click();

    const drawer = page.locator("[data-kb-sheet]");
    await expect(drawer).toBeVisible();
    await expect(drawer.locator(".kb-navlist__row").first()).toBeVisible();

    // W3 — the hidden header pills' destinations are homed as drawer rows
    // (mobile's ONLY route to /inbox + /anchors: the bottom bar homes just
    // Recent/Search/Memory/Lists). Badges carry the same counts the pills
    // showed — ≥1 thanks to the seeds.
    const inboxRow = drawer.getByTestId("drawer-inbox");
    await expect(inboxRow).toBeVisible();
    await expect(inboxRow.locator(".kb-navlist__badge")).toHaveText(/[1-9]/);
    const anchorsRow = drawer.getByTestId("drawer-anchors");
    await expect(anchorsRow).toBeVisible();
    await expect(anchorsRow.locator(".kb-navlist__badge")).toHaveText(/[1-9]/);

    // Regression guard: toggling a filter changes ?…= but must NOT close the
    // drawer (the close-effect was keyed on loc.search and slammed it shut on
    // every tag tap; now keyed on loc.pathname only).
    await drawer.locator(".kb-side__dates button", { hasText: "7d" }).click();
    await expect(page).toHaveURL(/since=7d/);
    await expect(drawer).toBeVisible();
    // …and the nav list survives the re-render (drawer didn't re-mount empty).
    await expect(drawer.locator(".kb-navlist__row").first()).toBeVisible();
  });

  test("a drawer nav row navigates and closes the drawer", async ({ page }) => {
    await page.goto(`${base()}/`);
    await page.locator("[data-kb-spine-menu]").click();

    const drawer = page.locator("[data-kb-sheet]");
    await expect(drawer).toBeVisible();
    // The destination rows are <Link>s; pick by accessible name.
    await drawer.getByRole("link", { name: "Worklog" }).click();
    await expect(page).toHaveURL(/\/sessions/);
    await expect(drawer).toHaveCount(0);
  });

});

test.describe("mobile library landing (OL L6)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("Spine search is an icon button; menu glyph is centred; bottom bar names the Library", async ({ page }) => {
    await page.goto(`${base()}/?kb=canon`);
    // PH2SHELLA: the fake input became an icon button (>= 44 wide and tall), so the
    // old one-line placeholder check is now "there is no placeholder to wrap".
    const search = page.locator(".kb-head").getByRole("button", { name: /open search/i });
    await expect(search).toBeVisible();
    const sb = (await search.boundingBox())!;
    expect(sb.width).toBeGreaterThanOrEqual(43.5);
    expect(sb.height).toBeGreaterThanOrEqual(43.5);
    await expect(page.locator(".kb-head .kb-search-mini__placeholder")).toHaveCount(0);
    const menu = page.locator("[data-kb-spine-menu]");
    const mb = (await menu.boundingBox())!;
    const glyph = await menu.evaluate((el) => {
      const r = document.createRange();
      r.selectNodeContents(el);
      const g = r.getBoundingClientRect();
      return { top: g.top, bottom: g.bottom };
    });
    const mid = (glyph.top + glyph.bottom) / 2;
    expect(Math.abs(mid - (mb.y + mb.height / 2))).toBeLessThan(4);
    await expect(page.locator(".kb-tabbar .kb-tabbar__tab").first()).toHaveText("Library");
  });

});
