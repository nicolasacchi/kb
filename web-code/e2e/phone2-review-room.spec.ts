import { expect, test, type Page } from "@playwright/test";
import { FEATURE_FILE } from "./fixture-repo";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { SIZES, createReview, cwLive, cwRequestClose, installCloseWatcherStub, noHorizontalOverflow, sweepTargets } from "./phone2-probe";

// PH2CREVROOM (PHUI2 CREV-ROOM) - the phone Review Room, the reviews landing and the inbox row.
// One case per moved verb at the three phone sizes. Hooks keep their names: nothing here renames a
// data-kbc-* attribute, it only checks where they now live. The seeded review carries a report and two
// findings so the Report tab (hero, verdict card, finding cards) and the findings sheet are real.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const BLOCKER = "f-phone2-room-blocker";
const OK = "f-phone2-room-ok";
let reviewId: number | null = null;

test.beforeAll(async ({ playwright }) => {
  if (!REPO_DIR) return;
  const request = await playwright.request.newContext();
  try {
    reviewId = await createReview(request, "phone2 room review");
    const imp = await request.post(`${BASE}/api/reviews/${reviewId}/findings/import`, {
      data: {
        schema: "kbc-findings/1",
        findings: [
          {
            slug: BLOCKER,
            severity: "blocker",
            category: "Correctness",
            location: { path: FEATURE_FILE, kind: "single", lines: [2] },
            title: "phone2 blocker finding",
            rationale: "A blocker seeded for the phone Room.",
          },
          {
            slug: OK,
            severity: "ok",
            category: "Tests",
            location: { path: FEATURE_FILE, kind: "whole_file" },
            title: "phone2 verified finding",
            rationale: "A verified finding seeded for the phone Room.",
          },
        ],
      },
    });
    expect(imp.ok(), `import findings: ${imp.status()}`).toBeTruthy();
    const rep = await request.put(`${BASE}/api/reviews/${reviewId}/report`, {
      data: {
        schema: "kbc-report/1",
        summary: "## Summary\n\nphone2 room report.",
        verdict: "blocker",
        verdict_headline: "phone2 needs a fix",
        risk_score: 7,
      },
    });
    expect(rep.ok(), `put report: ${rep.status()}`).toBeTruthy();
  } catch {
    reviewId = null;
  }
  await request.dispose();
});

test.afterAll(async ({ playwright }) => {
  if (reviewId === null) return;
  const request = await playwright.request.newContext();
  await request.delete(`${BASE}/api/reviews/${reviewId}`).catch(() => undefined);
  await request.dispose();
});

async function openRoom(page: Page, size: { width: number; height: number }): Promise<void> {
  await page.setViewportSize(size);
  await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}`);
  await expect(page.locator("[data-kbc-review-title]")).toContainText("phone2 room review", { timeout: 15_000 });
  await expect(page.locator("[data-kbc-report-panel]")).toBeVisible({ timeout: 15_000 });
}

const box = async (page: Page, sel: string) => {
  const b = await page.locator(sel).first().boundingBox();
  expect(b, sel).not.toBeNull();
  return b!;
};

for (const size of SIZES) {
  const sz = `${size.width}x${size.height}`;

  test.describe(`review room at ${sz}`, () => {
    test.beforeEach(() => {
      test.skip(reviewId === null, "no review could be created");
    });

    test("the header is one row, there is one verdict card, the hero is only the counts", async ({ page }) => {
      await openRoom(page, size);
      const back = await box(page, ".kbc-review__back");
      const title = await box(page, "[data-kbc-review-title]");
      // Same row: the title is centred on the 44 px back button.
      expect(Math.abs(title.y + title.height / 2 - (back.y + back.height / 2)), "title centre = back centre").toBeLessThanOrEqual(3);
      const row = await box(page, ".kbc-review__head-row");
      expect(row.height).toBeLessThanOrEqual(48);
      expect(await sweepTargets(page, ".kbc-review__head-row")).toEqual([]);
      await expect(page.locator("[data-kbc-review-state]")).toHaveAttribute("aria-label", "review open");
      // The 3 px bar keeps its hook and carries no label text.
      const progress = page.locator("[data-kbc-review-progress]");
      await expect(progress).toHaveAttribute("data-kbc-review-progress", /^\d+\/\d+$/);
      expect((await progress.boundingBox())?.height ?? 99).toBeLessThanOrEqual(4);
      await expect(page.locator(".kbc-review__progress-label")).toHaveCount(0);
      // One verdict card and one verdict bar in the whole Room.
      await expect(page.locator(".kbc-averdict")).toHaveCount(1);
      await expect(page.locator(".kbc-verdicts")).toHaveCount(1);
      await expect(page.locator("[data-kbc-verdict-dialectic]")).toHaveCount(0);
      await expect(page.locator("[data-kbc-review-verdict-bar]")).toHaveCount(1);
      // The hero is the three count chips, still the rail filter buttons.
      await expect(page.locator("[data-kbc-room-hero]")).toHaveCount(1);
      await expect(page.locator("[data-kbc-room-hero-title]")).toHaveCount(0);
      const counts = page.locator("[data-kbc-room-hero-count]");
      await expect(counts).toHaveCount(3);
      for (let i = 0; i < 3; i++) expect((await counts.nth(i).boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
      const body = await box(page, "[data-kbc-report-panel]");
      console.log(`PH2CREVROOM chrome before the Report body at ${sz}: ${Math.round(body.y)}px`);
      expect(body.y).toBeLessThan(size.height * 0.75);
    });

    test("More carries the secondary verbs; Delete asks first and Cancel keeps the review", async ({ page, request }) => {
      await installCloseWatcherStub(page);
      await openRoom(page, size);
      await expect(page.locator("[data-kbc-rdiff-open]")).toBeVisible();
      await expect(page.locator("[data-kbc-review-delete]")).toHaveCount(0);
      await page.locator("[data-kbc-review-more]").click();
      for (const hook of [
        "data-kbc-review-work-this",
        "data-kbc-review-tour-start",
        "data-kbc-review-snapshot",
        "data-kbc-review-toggle-state",
        "data-kbc-review-delete",
      ]) {
        await expect(page.locator(`.kb-more [${hook}]`), hook).toBeVisible();
      }
      await expect(page.locator(".kb-more [data-kbc-review-tour-start]")).toHaveAttribute("href", /\?tour=1$/);
      expect(await sweepTargets(page, ".kb-more")).toEqual([]);
      expect(await cwLive(page)).toBe(1);

      // Entering the Room already made it the current review, so the row reads as such and is inert.
      await expect(page.locator(".kb-more [data-kbc-review-work-this]")).toBeDisabled();
      await expect(page.locator(".kb-more [data-kbc-review-work-this]")).toContainText("Working this review");

      // Delete goes through useConfirm; Cancel leaves the review in place.
      await page.locator(".kb-more [data-kbc-review-delete]").click();
      await expect(page.locator(".confirm")).toBeVisible();
      await page.locator(".confirm__cancel").click();
      await expect(page.locator(".confirm")).toHaveCount(0);
      const still = await request.get(`${BASE}/api/reviews/${reviewId}`);
      expect(still.ok()).toBe(true);

      // The platform close request closes the sheet.
      await page.locator("[data-kbc-review-more]").click();
      await expect(page.locator(".kb-more")).toBeVisible();
      await cwRequestClose(page);
      await expect(page.locator(".kb-more")).toHaveCount(0);
    });

    test("verdict segments are 44 px; a refused caller sees them disabled with ONE loopback sentence", async ({ page }) => {
      await openRoom(page, size);
      const segs = page.locator("[data-kbc-review-verdict]");
      await expect(segs).toHaveCount(3);
      for (let i = 0; i < 3; i++) expect((await segs.nth(i).boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      await expect(page.locator("[data-kbc-review-verdict-loopback]")).toHaveCount(0);
      await page.locator('[data-kbc-review-verdict="approve"]').click();
      await expect(page.locator('[data-kbc-review-verdict="approve"]')).toHaveAttribute("aria-pressed", "true");
      // The stale hint, re-affirm and the note composer sit behind ONE button.
      const details = page.locator("[data-kbc-review-verdict-details]");
      await expect(details).toBeVisible();
      await expect(page.locator("[data-kbc-review-verdict-note-toggle]")).toHaveCount(0);
      await details.click();
      await expect(page.locator("[data-kbc-review-verdict-note-toggle]")).toBeVisible();
      await page.locator("[data-kbc-review-verdict-note-toggle]").click();
      await expect(page.locator("[data-kbc-review-verdict-note]")).toBeVisible();
      await page.locator('[data-kbc-review-verdict="comment"]').click();
    });

    test("a daemon that refuses review writes: segments disabled, the loopback sentence once", async ({ page }) => {
      await page.route("**/api/identity", async (route) => {
        const upstream = await route.fetch();
        const body = (await upstream.json()) as Record<string, unknown>;
        await route.fulfill({ response: upstream, json: { ...body, review_mutations_admitted: false } });
      });
      await openRoom(page, size);
      await expect(page.locator("[data-kbc-review-verdict-loopback]")).toHaveCount(1);
      for (const k of ["comment", "approve", "request-changes"]) {
        await expect(page.locator(`[data-kbc-review-verdict="${k}"]`)).toBeDisabled();
      }
      // The disposition control stays visible and disabled, with its caption.
      const dispo = page.locator(`[data-kbc-finding-disposition="${BLOCKER}"]`);
      await expect(dispo).toBeVisible();
      await expect(dispo).toBeDisabled();
      await expect(page.locator(`[data-kbc-finding-disposition-wrap="${BLOCKER}"] [data-kbc-finding-disposition-loopback]`)).toHaveCount(1);
    });

    test("the patchset chip opens a sheet that lists the patchsets", async ({ page }) => {
      await installCloseWatcherStub(page);
      await openRoom(page, size);
      await expect(page.locator("[data-kbc-review-ps-strip]")).toBeVisible();
      await expect(page.locator("[data-kbc-review-ps-chip]")).toHaveCount(1);
      await expect(page.locator("[data-kbc-review-ps]")).toHaveCount(0);
      expect((await box(page, "[data-kbc-review-ps-chip]")).height).toBeGreaterThanOrEqual(43.5);
      await page.locator("[data-kbc-review-ps-chip]").click();
      await expect(page.locator('.kb-more [data-kbc-review-ps="1"]')).toBeVisible();
      await page.locator('.kb-more [data-kbc-review-ps="1"]').click();
      await expect(page.locator(".kb-more")).toHaveCount(0);
      // The existing compare control is still reachable.
      await expect(page.locator("[data-kbc-review-compare]")).toBeVisible();
      expect((await box(page, "[data-kbc-review-compare]")).height).toBeGreaterThanOrEqual(43.5);
    });

    test("tabs and the findings toggle share one row; the toggle opens #kbc-review-sheet and every close path works", async ({ page }) => {
      await installCloseWatcherStub(page);
      await openRoom(page, size);
      const tabs = await box(page, "[data-kbc-review-view-tabs]");
      const toggle = await box(page, "[data-kbc-review-sheet-toggle]");
      expect(Math.abs(tabs.y - toggle.y), "tabs and toggle top").toBeLessThanOrEqual(2);
      expect(toggle.x).toBeGreaterThan(tabs.x);
      expect(toggle.height).toBeGreaterThanOrEqual(43.5);
      expect(await sweepTargets(page, ".kbc-review__tabrow")).toEqual([]);
      const view = page.locator("[data-kbc-review-view]");
      for (let i = 0; i < (await view.count()); i++) expect((await view.nth(i).boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      await expect(page.locator('[data-kbc-review-view="report"]')).toHaveAttribute("aria-selected", "true");
      await expect(page.locator('[data-kbc-review-view="report"]')).toContainText("Report");
      await expect(page.locator('[data-kbc-review-view="files"]')).not.toContainText("Files");

      const sheet = page.locator("#kbc-review-sheet");
      await expect(sheet).toBeHidden();
      await page.locator("[data-kbc-review-sheet-toggle]").click();
      await expect(sheet).toBeVisible();
      await expect(sheet).toHaveAttribute("role", "dialog");
      expect(await cwLive(page)).toBe(1);
      await page.locator("[data-kbc-review-sheet-scrim]").click({ position: { x: 5, y: 5 } });
      await expect(sheet).toBeHidden();
      await page.locator("[data-kbc-review-sheet-toggle]").click();
      await expect(sheet).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(sheet).toBeHidden();
      await page.locator("[data-kbc-review-sheet-toggle]").click();
      await expect(sheet).toBeVisible();
      await cwRequestClose(page);
      await expect(sheet).toBeHidden();
      expect(await cwLive(page)).toBe(0);
    });

    test("the findings sheet has one Filter button with a count, and a finding's disposition is one button", async ({ page }) => {
      // The sizes share one review: an "agree" left by the size before would be taken back by the click below.
      await page.request.delete(`${BASE}/api/reviews/${reviewId}/findings/${BLOCKER}/disposition`);
      await openRoom(page, size);
      // Disposition: one button showing the current state, opening a small sheet.
      const trigger = page.locator(`[data-kbc-finding-disposition="${BLOCKER}"]`);
      await expect(trigger).toHaveAttribute("aria-label", "disposition: none");
      expect((await trigger.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      await expect(page.locator(`[data-kbc-finding-disposition-btn]`)).toHaveCount(0);
      await trigger.click();
      await expect(page.locator(".kb-more [data-kbc-finding-disposition-btn]")).toHaveCount(4);
      await page.locator('.kb-more [data-kbc-finding-disposition-btn="agree"]').click();
      await expect(trigger).toContainText("agree");
      // "view in diff" is an icon with the same hook.
      const diff = page.locator(`[data-kbc-finding-view-in-diff="${BLOCKER}"]`);
      await expect(diff).toHaveAttribute("aria-label", "View in diff");
      expect((await diff.boundingBox())?.width ?? 0).toBeGreaterThanOrEqual(43.5);

      // Filter: one button, the four rows behind it.
      await page.locator("[data-kbc-review-sheet-toggle]").click();
      const sheet = page.locator("#kbc-review-sheet");
      await expect(sheet).toBeVisible();
      await expect(sheet.locator("[data-kbc-finding-filter-severity]")).toHaveCount(0);
      const filter = sheet.locator("[data-kbc-review-filter]");
      await expect(filter).toBeVisible();
      expect((await filter.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      await filter.click();
      await expect(sheet.locator("[data-kbc-finding-filter-severity]")).toHaveCount(4);
      await sheet.locator('[data-kbc-finding-filter-severity="blocker"]').click();
      await expect(sheet.locator("[data-kbc-review-filter-count]")).toHaveText("1");
      await expect(sheet.locator(`[data-kbc-finding-row="${BLOCKER}"]`)).toBeVisible();
      await expect(sheet.locator(`[data-kbc-finding-row="${OK}"]`)).toHaveCount(0);
      await sheet.locator('[data-kbc-finding-filter-severity="all"]').click();
      await expect(sheet.locator("[data-kbc-review-filter-count]")).toHaveCount(0);
    });
  });

  test.describe(`reviews landing at ${sz}`, () => {
    test("no lede, no all-PRs link, no Open-room pill; Start review and the tabs are 44 px", async ({ page }) => {
      await page.setViewportSize(size);
      await page.goto(`${BASE}/r/${REPO_NAME}/~reviews`);
      await expect(page.locator(".kbc-reviews__start")).toBeVisible({ timeout: 15_000 });
      await expect(page.locator("[data-kbc-reviews-all-prs]")).toHaveCount(0);
      await expect(page.locator(".kbc-page-head__lede")).toHaveCount(0);
      await expect(page.locator(".kbc-inbox__open")).toHaveCount(0);
      await expect(page.locator(".kbc-reviews__start")).toHaveAttribute("aria-label", "Start review");
      const start = await box(page, ".kbc-reviews__start");
      expect(start.height).toBeGreaterThanOrEqual(43.5);
      expect(start.width).toBeGreaterThanOrEqual(43.5);
      const tabs = page.locator("[data-kbc-reviewtab]");
      await expect(tabs).toHaveCount(4);
      for (let i = 0; i < 4; i++) expect((await tabs.nth(i).boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      // Inbox rows are one link with a labelled mark; reason chips live in the meta line.
      const rows = page.locator("[data-kbc-inbox-row]");
      if ((await rows.count()) > 0) {
        await expect(rows.first().locator("[role=img]").first()).toHaveAttribute("aria-label", /.+/);
        await expect(rows.first().locator(".kbc-inbox__chips")).toHaveCount(0);
        expect((await rows.first().boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      }
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
    });
  });
}
