import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { FEATURE_BRANCH, FEATURE_FILE } from "./fixture-repo";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { armTypingProbe, createReview, cwLive, cwMade, cwRequestClose, escapeIn, hasRealCloseWatcher, installCloseWatcherStub } from "./phone2-probe";

/// PHUI2 unit 0b - split out of mobile.spec.ts (a pure move: same titles, same assertions) so the phone
/// units that own the review cockpit and the full-page diff edit a file of their own. The original header follows.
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

/// V4.M1 — review cockpit sheet + full-page-diff file drawer + coarse
/// comment pill. Existing Reader cases above stay byte-identical.

async function emulateCoarsePointer(page: Page): Promise<void> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setEmulatedMedia", {
    features: [
      { name: "pointer", value: "coarse" },
      { name: "any-pointer", value: "coarse" },
    ],
  });
}
test.describe("Review cockpit sheet (390×844)", () => {
  test.use({ viewport: MOBILE_VIEWPORT });

  test("toggle opens the threads sheet; scrim and Escape dismiss it", async ({ page, request }) => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set — global-setup didn't run");
    const reviewId = await createReview(request, "e2e mobile cockpit sheet");
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}`);
    await expect(page.locator("[data-kbc-review-title]")).toContainText("e2e mobile cockpit sheet");

    const toggle = page.locator("[data-kbc-review-sheet-toggle]");
    await expect(toggle).toBeVisible();
    await expect(toggle.locator("[data-kbc-review-sheet-toggle-badge]")).toBeVisible();
    await expect(page.locator("#kbc-review-sheet")).toBeHidden();

    await toggle.click();
    const sheet = page.locator("#kbc-review-sheet");
    await expect(sheet).toBeVisible();
    await expect(sheet).toHaveAttribute("role", "dialog");
    await expect(sheet).toHaveAttribute("aria-modal", "true");
    await expect(sheet.locator("[data-kbc-review-threads]")).toBeVisible();
    await expect(page.locator("[data-kbc-review-sheet-scrim]")).toBeVisible();

    await page.locator("[data-kbc-review-sheet-scrim]").click({ position: { x: 5, y: 5 } });
    await expect(sheet).toBeHidden();

    await toggle.click();
    await expect(sheet).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(sheet).toBeHidden();
  });
});

test.describe("Review cockpit desktop-parity (1280×720)", () => {
  test.use({ viewport: DESKTOP_VIEWPORT });

  test("the side panel stays in-grid with no dialog role and no toggle visible", async ({
    page,
    request,
  }) => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set — global-setup didn't run");
    const reviewId = await createReview(request, "e2e desktop review parity");
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}`);
    await expect(page.locator("[data-kbc-review-title]")).toContainText("e2e desktop review parity");
    await expect(page.locator("[data-kbc-review-files]")).toBeVisible({ timeout: 10_000 });

    const aside = page.locator(".kbc-review__side");
    await expect(aside).toBeVisible();
    await expect(aside).not.toHaveAttribute("role");
    await expect(page.locator("#kbc-review-sheet")).toHaveCount(0);
    await expect(page.locator(".kbc-review__sheet-head")).toHaveCount(0);
    await expect(page.locator("[data-kbc-review-sheet-toggle]")).toBeHidden();
    // ── V76-R2a — the Review Room replaced the pre-Room sticky 280px aside
    // with a resizable dock inside a react-resizable-panels Group, so the
    // two pins that used to sit here (`position: sticky` on the aside, a
    // literal `280px` in the body's `grid-template-columns`) asserted a
    // layout the design RETIRED. They were removed, not "fixed" back — the
    // desktop-parity contract that survives is: the rail is in the grid VIA
    // the resizable group, it is not a sheet and not a fixed overlay, and a
    // fresh profile starts it at the rail module's default width. The
    // library computes panel geometry at runtime (px/fr, not a literal
    // `25%` in a CSS string), so the width pin below is the OBSERVED ratio,
    // never a `toHaveCSS` on a hardcoded value — a px-pinned regex here is
    // exactly the brittleness that broke this spec. ──

    // In-grid proof: the aside is a DOM descendant of the resizable Group
    // (`.kbc-review__body--room`). The ≤860px branch renders the plain
    // `.kbc-review__body` div WITHOUT the `--room` modifier, so this
    // locator can only match the desktop dock.
    const roomGroup = page.locator(".kbc-review__body--room");
    await expect(roomGroup).toBeVisible();
    await expect(roomGroup.locator(".kbc-review__side")).toHaveCount(1);
    // Not a sheet / not an overlay: `styles/review-room.css` pins the
    // docked aside to `position: static` (sticky does not stick inside the
    // Panel's overflow box; `fixed`/`absolute` would lift it out of the
    // grid). This one computed-style read rejects every out-of-flow
    // positioning at once.
    await expect(aside).toHaveCSS("position", "static");
    // Default width: this test runs on a fresh browser profile, so
    // `kbc:review-rail` is absent from localStorage and the rail sits at
    // its DEFAULT. The expected percent mirrors REVIEW_RAIL_DEFAULT_WIDTH
    // in `src/lib/reviewRail.ts` — the single source of truth, cited here
    // rather than imported because this e2e tsconfig deliberately does not
    // type-check the app sources (no DOM lib; no e2e spec imports `src/`).
    const RAIL_DEFAULT_WIDTH_PCT = 25; // src/lib/reviewRail.ts: REVIEW_RAIL_DEFAULT_WIDTH
    const groupBox = await roomGroup.boundingBox();
    const railBox = await aside.boundingBox();
    expect(groupBox, "the Room group's bounding box").toBeTruthy();
    expect(railBox, "the rail aside's bounding box").toBeTruthy();
    const railPct = (railBox!.width / groupBox!.width) * 100;
    // ±3pp absorbs the 5px separator and the library's px rounding —
    // review-room-rail.spec.ts measured ~24px of cross-reload noise at
    // this viewport (≈2pp of the ~1240px group).
    expect(railPct, "rail width ≈ the default 25% of the Room group").toBeGreaterThan(
      RAIL_DEFAULT_WIDTH_PCT - 3,
    );
    expect(railPct, "rail width ≈ the default 25% of the Room group").toBeLessThan(
      RAIL_DEFAULT_WIDTH_PCT + 3,
    );
  });
});

const RDIFF_MOBILE_FILE = "e2e_rdiff_mobile.rs";
const RDIFF_MOBILE_BRANCH = "e2e-rdiff-mobile";

function git(args: string[]): string {
  return execFileSync("git", ["-C", REPO_DIR, ...args], { encoding: "utf-8" }).trim();
}

function tryGit(args: string[]): void {
  try {
    execFileSync("git", ["-C", REPO_DIR, ...args], { stdio: "ignore" });
  } catch {
    // best-effort cleanup
  }
}

test.describe("Review full-page diff mobile (390×844)", () => {
  test.use({ viewport: MOBILE_VIEWPORT });

  test.afterAll(() => {
    if (!REPO_DIR) return;
    tryGit(["checkout", "main"]);
    tryGit(["branch", "-D", RDIFF_MOBILE_BRANCH]);
  });

  test("files toggle opens the drawer; tapping a row scrolls and closes", async ({ page, request }) => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set — global-setup didn't run");

    tryGit(["checkout", "main"]);
    tryGit(["branch", "-D", RDIFF_MOBILE_BRANCH]);
    git(["checkout", "-q", "-b", RDIFF_MOBILE_BRANCH, FEATURE_BRANCH]);
    writeFileSync(join(REPO_DIR, RDIFF_MOBILE_FILE), "fn e2e_rdiff_mobile() -> i32 { 1 }\n");
    git(["add", RDIFF_MOBILE_FILE]);
    git(["commit", "-q", "-m", "e2e rdiff mobile second file"]);
    git(["checkout", "-q", "main"]);

    const reviewId = await createReview(request, "e2e mobile rdiff files", RDIFF_MOBILE_BRANCH);
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}/diff`);
    await expect(page.locator("[data-kbc-rdiff]")).toBeVisible({ timeout: 10_000 });
    await expect(page.locator("[data-kbc-rdiff-file]")).toHaveCount(2, { timeout: 10_000 });

    const toggle = page.locator("[data-kbc-rdiff-files-toggle]");
    await expect(toggle).toBeVisible();
    await expect(page.locator("[data-kbc-rdiff-jump]")).toBeHidden();
    await expect(page.locator("[data-kbc-drawer]")).toHaveCount(0);

    await toggle.click();
    const drawer = page.locator("[data-kbc-drawer]");
    await expect(drawer).toBeVisible();
    const row = drawer.locator(`[data-kbc-rdiff-drawer-file="${RDIFF_MOBILE_FILE}"]`);
    await expect(row).toBeVisible();
    await row.click();

    await expect(page.locator("[data-kbc-drawer]")).toHaveCount(0);
    const section = page.locator(`[data-kbc-rdiff-file="${RDIFF_MOBILE_FILE}"]`);
    await expect(section).toBeVisible();
    const box = await section.boundingBox();
    expect(box, "tapped file section should be in the viewport").toBeTruthy();
    expect(box!.y).toBeLessThan(MOBILE_VIEWPORT.height);
  });
});

test.describe("Review diff coarse-pointer pill", () => {
  test.use({ viewport: MOBILE_VIEWPORT, hasTouch: true, isMobile: true });

  test("tapping a review line shows the pill; tapping the pill opens the composer", async ({
    page,
    request,
  }) => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set — global-setup didn't run");
    await emulateCoarsePointer(page);

    const reviewId = await createReview(request, "e2e mobile diff pill");
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}/diff`);
    await expect(page.locator("[data-kbc-rdiff]")).toBeVisible({ timeout: 10_000 });

    const line = page.locator(`[data-kbc-rdiff-file="${FEATURE_FILE}"] .kbc-diff__line`).first();
    await expect(line).toBeVisible({ timeout: 10_000 });
    await line.click();

    const pill = page.locator("[data-kbc-diff-pill]");
    await expect(pill).toBeVisible();
    await expect(line).toHaveClass(/is-picked/);
    await pill.locator('[data-kbc-diff-pill-side="new"]').click();
    await expect(page.locator("[data-kbc-review-composer]")).toBeVisible();
  });
});

test.describe("Close request (AH4)", () => {
  test.use({ viewport: MOBILE_VIEWPORT });

  test("the Room findings sheet closes on the platform request", async ({ page, request }) => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set — global-setup didn't run");
    await installCloseWatcherStub(page);
    const reviewId = await createReview(request, "e2e close request sheet");
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}`);
    await expect(page.locator("[data-kbc-review-title]")).toContainText("e2e close request sheet");
    await page.locator("[data-kbc-review-sheet-toggle]").click();
    await expect(page.locator("#kbc-review-sheet")).toBeVisible();
    expect(await cwLive(page)).toBe(1);
    await cwRequestClose(page);
    await expect(page.locator("#kbc-review-sheet")).toBeHidden();
    expect(await cwLive(page)).toBe(0);
  });
});

test.describe("Close request typing guards on the real CloseWatcher (AH4)", () => {
  test.use({ viewport: MOBILE_VIEWPORT });

  test("a typed Esc in the Room findings sheet never closes it; a bare Esc does", async ({
    page,
    request,
  }) => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set — global-setup didn't run");
    const reviewId = await createReview(request, "e2e close request typing");
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}`);
    await expect(page.locator("[data-kbc-review-title]")).toContainText("e2e close request typing");
    expect(await hasRealCloseWatcher(page), "Playwright Chromium ships CloseWatcher").toBe(true);
    await page.locator("[data-kbc-review-sheet-toggle]").click();
    const sheet = page.locator("#kbc-review-sheet");
    await expect(sheet).toBeVisible();
    await armTypingProbe(page, "#kbc-review-sheet");

    for (const kind of ["input", "textarea", "editable"]) {
      const prevented = await escapeIn(page, `[data-ah4-typing="${kind}"]`);
      expect(prevented, `${kind}: the Esc reached the close request`).toBe(false);
      await expect(sheet, `${kind}: the sheet stays open`).toBeVisible();
    }

    await escapeIn(page, "[data-ah4-plain]");
    await expect(sheet).toBeHidden();
  });
});

test.describe("Close request desktop parity (AH4)", () => {
  test.use({ viewport: DESKTOP_VIEWPORT });

  test("the Room's sheet state opened on desktop creates no watcher", async ({ page, request }) => {
    test.skip(!REPO_DIR, "KB_CODE_E2E_REPO_DIR not set — global-setup didn't run");
    await installCloseWatcherStub(page);
    const reviewId = await createReview(request, "e2e close request desktop");
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}`);
    await expect(page.locator("[data-kbc-review-title]")).toContainText("e2e close request desktop");
    const toggle = page.locator("[data-kbc-review-sheet-toggle]");
    await toggle.dispatchEvent("click");
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await page.waitForTimeout(250);
    expect(await cwMade(page)).toBe(0);
  });
});
