import { expect, test } from "@playwright/test";
import { CALLER_FILE, KNOWN_FILE, KNOWN_SYMBOL, TEXT_NEEDLE } from "./fixture-repo";
import { BASE, REPO_NAME } from "./helpers";
import { armTypingProbe, cwLive, cwMade, cwRequestClose, escapeIn, hasRealCloseWatcher, installCloseWatcherStub } from "./phone2-probe";

/// PHUI2 unit 0b - split out of mobile.spec.ts (a pure move: same titles, same assertions) so the phone
/// units that own the reader edit a file of their own. The original header follows.
///
/// F5 ("kb-code v2 — The Operable Reader", mobile shell) end to end: the
/// hamburger-driven tree drawer, the inspector's mobile bottom sheet, splits
/// stacking vertically at a phone's width, and — the invariant this whole
/// suite exists to police — that NONE of it leaks into the desktop DOM. Runs
/// against the SAME fixture repo every other e2e spec shares.
///
/// Mobile specs pin the viewport to 390×844 (a common phone size); the
/// desktop-parity spec pins 1280×720 explicitly rather than relying on the
/// config's own "Desktop Chrome" default, so this file's intent reads
/// correctly even if that default ever changes.

const MOBILE_VIEWPORT = { width: 390, height: 844 };
const DESKTOP_VIEWPORT = { width: 1280, height: 720 };

test.describe("Reader mobile shell (390×844)", () => {
  test.use({ viewport: MOBILE_VIEWPORT });

  test("the hamburger opens the tree drawer; selecting a file closes it", async ({ page }) => {
    await page.goto(`${BASE}/r/${REPO_NAME}`);

    const burger = page.locator("[data-kbc-burger]");
    await expect(burger).toBeVisible();
    // Closed by default on a cold mobile load — no drawer mounted yet.
    await expect(page.locator("[data-kbc-drawer]")).toHaveCount(0);

    await burger.click();
    const drawer = page.locator("[data-kbc-drawer]");
    await expect(drawer).toBeVisible();
    await expect(page.locator("[data-kbc-drawer-scrim]")).toBeVisible();

    await drawer.locator(".kbc-tree__row", { hasText: KNOWN_FILE }).click();

    await expect(page).toHaveURL(new RegExp(`/r/${REPO_NAME}/${KNOWN_FILE}(\\?|$)`));
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });
    // Selecting a file closed the drawer (it unmounts after its close
    // transition — see MobileDrawer.tsx).
    await expect(page.locator("[data-kbc-drawer]")).toHaveCount(0);
  });

  test("Escape and a scrim tap both dismiss the tree drawer", async ({ page }) => {
    await page.goto(`${BASE}/r/${REPO_NAME}`);

    await page.locator("[data-kbc-burger]").click();
    await expect(page.locator("[data-kbc-drawer]")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.locator("[data-kbc-drawer]")).toHaveCount(0);

    await page.locator("[data-kbc-burger]").click();
    await expect(page.locator("[data-kbc-drawer]")).toBeVisible();
    // The drawer itself only spans `min(86vw, 320px)` of the 390px
    // viewport — click the scrim in the sliver to its right, clear of the
    // drawer panel (a point inside the panel's own bounds would hit ITS
    // markup instead, since it paints on top of the full-bleed scrim there).
    await page.locator("[data-kbc-drawer-scrim]").click({ position: { x: 370, y: 400 } });
    await expect(page.locator("[data-kbc-drawer]")).toHaveCount(0);
  });

  test("the inspector sheet opens with the rail, shows the annotations panel, and a scrim tap dismisses it", async ({
    page,
  }) => {
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });

    const toggle = page.locator("[data-kbc-inspector-toggle]");
    await expect(toggle).toBeVisible();
    await toggle.click();

    const sheet = page.locator("#kbc-reader-sheet");
    await expect(sheet).toBeVisible();
    await expect(page.locator("[data-kbc-sheet-scrim]")).toBeVisible();
    // The full icon rail rides inside the sheet — same tabs as desktop.
    // OL-C4: five homes (All, Understand, History, Notes, Facts); Review
    // appears only with an open review for this file, and this fixture has none.
    await expect(sheet.locator("[data-kbc-itab]")).toHaveCount(5);

    await sheet.locator('[data-kbc-itab="notes"]').click();
    await expect(sheet.locator(".kbc-annotations")).toBeVisible();

    await page.locator("[data-kbc-sheet-scrim]").click({ position: { x: 5, y: 5 } });
    // Unlike the tree drawer (which unmounts its children on close), the
    // inspector sheet is the SAME `<aside>` desktop renders inline — closing
    // it is a pure CSS state change (`.kbc-reader--sheet-open` removed), not
    // an unmount, so the assertion is visibility, not DOM presence.
    await expect(sheet).toBeHidden();
  });

  test("a ?pane2= URL stacks both panes vertically instead of side by side", async ({ page }) => {
    const pane2Value = encodeURIComponent(`${CALLER_FILE}@:`);
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}?pane2=${pane2Value}`);

    const panes = page.locator(".kbc-reader__pane");
    await expect(panes).toHaveCount(2);
    await expect(panes.nth(0)).toContainText(TEXT_NEEDLE, { timeout: 10_000 });
    await expect(panes.nth(1)).toContainText("caller_one", { timeout: 10_000 });

    // Stacked (column), not side-by-side (row) — CSS-only, no logic fork:
    // `Reader.tsx` renders the identical two-pane markup at every viewport.
    await expect(page.locator(".kbc-reader__panes")).toHaveCSS("flex-direction", "column");
  });
});

test.describe("Reader desktop shell stays byte-identical (1280×720)", () => {
  test.use({ viewport: DESKTOP_VIEWPORT });

  test("the inspector aside renders with no dialog role and no sheet chrome", async ({ page }) => {
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });

    // The aside exists, undocked from any mobile machinery — `asSheet` is
    // `false` on desktop (isMobile is always false there), so `InspectorRail`
    // spreads an EMPTY object where the sheet's `role`/`aria-modal`/`id`
    // would go.
    const aside = page.locator(".kbc-reader__outline");
    await expect(aside).toBeVisible();
    const inspector = aside.locator(".kbc-inspector");
    await expect(inspector).toHaveCount(1);
    await expect(inspector).not.toHaveAttribute("role");
    await expect(inspector).not.toHaveAttribute("id", "kbc-reader-sheet");
    await expect(page.locator(".kbc-inspector__sheet-head")).toHaveCount(0);
    await expect(page.locator("#kbc-reader-sheet")).toHaveCount(0);

    // The mobile entry points are mounted (so a resize down to a phone
    // works without a remount) but CSS-hidden at this width.
    await expect(page.locator("[data-kbc-burger]")).toBeHidden();
    await expect(page.locator("[data-kbc-inspector-toggle]")).toBeHidden();

    // A split still renders side by side (row), not stacked.
    await expect(page.locator(".kbc-reader__panes")).toHaveCSS("flex-direction", "row");
  });
});

test.describe("Close request (AH4)", () => {
  test.use({ viewport: MOBILE_VIEWPORT });

  test("reader inspector sheet and tree drawer close on the platform request", async ({ page }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });
    expect(await cwMade(page)).toBe(0);
    const len = await page.evaluate(() => history.length);

    await page.locator("[data-kbc-inspector-toggle]").click();
    await expect(page.locator(".kbc-reader--sheet-open")).toHaveCount(1);
    expect(await cwLive(page)).toBe(1);
    await cwRequestClose(page);
    await expect(page.locator(".kbc-reader--sheet-open")).toHaveCount(0);
    await expect(page.locator("#kbc-reader-sheet")).toBeHidden();
    expect(await cwLive(page)).toBe(0);
    expect(await page.evaluate(() => history.length)).toBe(len);

    await page.locator("[data-kbc-burger]").click();
    await expect(page.locator("[data-kbc-drawer]")).toBeVisible();
    expect(await cwLive(page)).toBe(1);
    await cwRequestClose(page);
    await expect(page.locator("[data-kbc-drawer]")).toHaveCount(0);
    expect(await cwLive(page)).toBe(0);
  });
});

test.describe("Close request typing guards on the real CloseWatcher (AH4)", () => {
  test.use({ viewport: MOBILE_VIEWPORT });

  test("a typed Esc in the reader sheet never closes it; a bare Esc does", async ({ page }) => {
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });
    expect(await hasRealCloseWatcher(page), "Playwright Chromium ships CloseWatcher").toBe(true);
    await page.locator("[data-kbc-inspector-toggle]").click();
    const open = page.locator(".kbc-reader--sheet-open");
    await expect(open).toHaveCount(1);
    await armTypingProbe(page, "#kbc-reader-sheet");

    // The vim buffer first. Its Esc never closes the sheet either; today the
    // vim layer prevents that keydown itself, so no close request runs for it
    // (`isInsideBuffer` in the call site's guard is the second line).
    await escapeIn(page, page.locator(".kbc-codeview .cm-content").first());
    await expect(open, "buffer: the sheet stays open").toHaveCount(1);

    // A typing target in the rail: the keydown reaches the close request, and
    // only `isEditableTarget` in the call site's guard keeps the sheet open.
    for (const kind of ["input", "textarea", "editable"]) {
      const prevented = await escapeIn(page, `[data-ah4-typing="${kind}"]`);
      expect(prevented, `${kind}: the Esc reached the close request`).toBe(false);
      await expect(open, `${kind}: the sheet stays open`).toHaveCount(1);
    }

    // A bare Esc on a non-typing target still dismisses (the existing Esc effect).
    await escapeIn(page, "[data-ah4-plain]");
    await expect(open).toHaveCount(0);
    await expect(page.locator("#kbc-reader-sheet")).toBeHidden();
  });
});

test.describe("Close request desktop parity (AH4)", () => {
  test.use({ viewport: DESKTOP_VIEWPORT });

  // The mobile toggles are mounted (CSS-hidden) at this width, and their click
  // handlers set `inspectorOpen` / `sheetOpen` with no viewport check, so a
  // dispatched click opens the state for real. Only the call sites'
  // `isMobile &&` gate keeps a watcher from being created.
  test("no watcher is ever created on desktop, even with the reader-tools state open", async ({
    page,
  }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });
    expect(await cwMade(page)).toBe(0);
    const toggle = page.locator("[data-kbc-inspector-toggle]");
    await toggle.dispatchEvent("click");
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await page.waitForTimeout(250);
    expect(await cwMade(page)).toBe(0);
  });
});
