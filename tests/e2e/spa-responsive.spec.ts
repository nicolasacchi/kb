import { test, expect } from "./test";
import { BASE } from "./helpers";
import { ARTIFACT, expectNoHorizontalScroll, seedHeaderPills, unseedHeaderPills, type HeaderSeed } from "./fixtures/phone2-fixtures";

// Responsive / mobile-shell coverage (MB-track). The default project runs at
// devices["Desktop Chrome"] (1280×720) — above the 860px breakpoint — so the
// `desktop` block guards against the mobile overhaul regressing the full
// chrome, and the `mobile` block (viewport 390×844, touch) asserts the
// hamburger drawer + compact header + immersive reading actually engage.
//
// Selectors are the SPA's stable chrome classes (matching the other specs):
//   [data-kb-spine-menu]    Spine menu button (mobile-only)
//   .kb-head .kb-doors   desktop view strip (Spine switcher slot)
//   .kb-head .kb-inbox / .kb-anchor   header pills (Spine right slot; hidden ≤860px — W3)
//   .kb-side                the Library's filters, behind its Filter button
//   [data-kb-sheet] / .kb-navlist    nav Sheet (OL-L1)
//   [data-testid=drawer-inbox/-anchors]  the pills' mobile homes (drawer rows)
//   .kb-ctxbar__lbl         word labels on detail action buttons (icon-only on mobile)
//   .kb-immersive-toggle    full-screen reading FAB (mobile-only)

//
// PHUI2 unit 0b split the mobile cases of this file per surface (a pure move, identical titles and
// assertions): spa-responsive.shell / .library / .reader-bar / .reader-tools. What stays here is the
// desktop block and the atlas case.

const base = () => BASE;

// ───────────────────────────── desktop (>860px) ─────────────────────────
test.describe("desktop layout", () => {
  test("gallery: full header strip, the filters behind one button, no hamburger, no x-overflow", async ({
    page,
  }) => {
    await page.goto(`${base()}/`);
    await expect(page.locator(".kb-selector-wrap .kb-ws")).toBeVisible();
    await expect(page.locator(".kb-head .kb-doors")).toBeVisible();
    await expect(page.getByRole("button", { name: "Filter", exact: true })).toBeVisible();
    await expect(page.locator(".kb-side")).toHaveCount(0);
    await expect(page.locator("[data-kb-spine-menu]")).toBeHidden();
    await expectNoHorizontalScroll(page);
  });

  test("detail: context bar keeps word labels, no immersive FAB", async ({
    page,
  }) => {
    await page.goto(`${base()}${ARTIFACT}`);
    const shareBtn = page.locator('[data-kb-act="share"]');
    await expect(shareBtn).toBeVisible();
    // Desktop keeps the word label beside the icon.
    await expect(shareBtn.locator(".kb-ctxbar__lbl")).toBeVisible();
    // The secondary verbs live in More, labelled and keyed.
    await page.locator('[data-kb-act="more"]').click();
    await expect(page.locator('[data-kb-act="copy-link"]')).toBeVisible();
    await expect(page.locator(".kb-immersive-toggle")).toBeHidden();
  });
});

// ───────────────────────────── mobile (≤860px) ──────────────────────────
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

  test("atlas: renders full-width + touch-enabled on mobile, no x-overflow", async ({
    page,
  }) => {
    await page.goto(`${base()}/?view=atlas`);
    const canvas = page.locator(".atlas__canvas");
    await expect(canvas).toBeAttached();
    // The canvas paints itself (the draw loop only runs with a non-zero box),
    // proving it's laid out + sized on a phone. We assert that via the data
    // attributes it stamps rather than Playwright's strict visibility check,
    // which is finicky on an aspect-ratio-sized <canvas> in headless chromium.
    await expect(canvas).toHaveAttribute("data-atlas-count", /[1-9]/);
    await expect(canvas).toHaveAttribute("data-first-dot", /\d/);
    // It must span the full content width — no sideways scroll on the page.
    const box = await canvas.boundingBox();
    expect(box, "canvas has a layout box").not.toBeNull();
    expect(box!.width).toBeGreaterThan(200);
    await expectNoHorizontalScroll(page);
    // Pointer-event gestures (pan/pinch/tap) need the browser to stop
    // claiming touch for scroll/zoom.
    const touchAction = await canvas.evaluate(
      (el) => getComputedStyle(el).touchAction,
    );
    expect(touchAction).toBe("none");
  });
});
