import { execFileSync } from "node:child_process";
import { rmSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { SIZES, createReview, noHorizontalOverflow, type Size } from "./phone2-probe";

// PH2CREVDIFF (PHUI2 CREV-DIFF) - the phone full-page review diff: ONE 44 px toolbar row that never
// scrolls sideways, a one-row file head with a start-truncated path, and 44 px pill / composer / drafts
// targets with 16 px inputs. Every data-kbc-rdiff-* hook keeps its name; the assertions only check where
// the controls now live (the toolbar's More sheet) and how big they are.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const TAP = 43.5; // sub-pixel layout can land at 43.98; a real regression is far below
let reviewId: number | null = null;

test.beforeAll(async ({ playwright }) => {
  if (!REPO_DIR) return;
  const request = await playwright.request.newContext();
  try {
    reviewId = await createReview(request, "phone2 review diff");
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

async function coarse(page: Page): Promise<void> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setEmulatedMedia", {
    features: [
      { name: "pointer", value: "coarse" },
      { name: "any-pointer", value: "coarse" },
    ],
  });
}

async function openDiff(page: Page, size: Size): Promise<void> {
  test.skip(reviewId === null, "no review could be created");
  await page.setViewportSize(size);
  await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}/diff`);
  await expect(page.locator("[data-kbc-rdiff]")).toBeVisible({ timeout: 15_000 });
  await expect(page.locator("[data-kbc-rdiff-file]").first()).toBeVisible({ timeout: 15_000 });
  // The review is shared by every test in a worker and "viewed" is server state: a file an earlier test left
  // viewed is collapsed and has no diff lines. Put it back to unviewed so each test starts from the same page.
  const section = page.locator('[data-kbc-rdiff-file="feature_x.rs"]');
  if ((await section.getAttribute("data-kbc-rdiff-collapsed")) === "1") {
    await section.locator("[data-kbc-review-viewed]").click();
    await expect(section).toHaveAttribute("data-kbc-rdiff-collapsed", "0");
  }
}

async function box(page: Page, sel: string) {
  const loc = page.locator(sel).first();
  await expect(loc, sel).toBeVisible();
  const b = await loc.boundingBox();
  expect(b, sel).not.toBeNull();
  return b!;
}

const diffState = (page: Page): Promise<string> =>
  page.evaluate(() =>
    [...document.querySelectorAll("[data-kbc-rdiff-file]")]
      .map((e) => `${e.getAttribute("data-kbc-rdiff-file")} collapsed=${e.getAttribute("data-kbc-rdiff-collapsed")}/${e.getAttribute("data-kbc-rdiff-collapsed-by")} body=${(e.querySelector(".kbc-rdiff__section-body")?.textContent ?? "none").slice(0, 160)}`)
      .join(" | ") + ` url=${location.href}`,
  );

const openMore = async (page: Page) => {
  await page.locator("[data-kbc-rdiff-more]").click();
  await expect(page.getByRole("dialog", { name: "Review diff options" })).toBeVisible();
};

for (const size of SIZES) {
  const sz = `${size.width}x${size.height}`;

  test.describe(`review diff phone ${sz}`, () => {
    test("toolbar is one row that never scrolls sideways; no Layout, no jump input", async ({ page }) => {
      await openDiff(page, size);
      const tb = page.locator("[data-kbc-rdiff-toolbar]");
      const m = await tb.evaluate((el) => ({ sw: el.scrollWidth, cw: el.clientWidth, h: el.getBoundingClientRect().height }));
      expect(m.h, `${sz} toolbar height`).toBeLessThanOrEqual(48);
      expect(m.sw, `${sz} toolbar scrollWidth`).toBeLessThanOrEqual(m.cw);
      await expect(page.locator("[data-kbc-rdiff-jump]")).toHaveCount(0);
      await expect(page.locator("[data-kbc-diff-mode-toggle]")).toHaveCount(0);
      await expect(page.locator(".kbc-rdiff__help")).toHaveCount(0);
      expect(await noHorizontalOverflow(page), `${sz} page overflow`).toBeLessThanOrEqual(0);
      const title = await box(page, "[data-kbc-rdiff-title]");
      expect(title.width, `${sz} title keeps room`).toBeGreaterThanOrEqual(48);
      for (const sel of [
        "[data-kbc-rdiff-back]",
        "[data-kbc-rdiff-files-toggle]",
        "[data-kbc-rdiff-next-file]",
        "[data-kbc-rdiff-more]",
      ]) {
        const b = await box(page, sel);
        expect(b.height, `${sz} ${sel} h`).toBeGreaterThanOrEqual(TAP);
        expect(b.width, `${sz} ${sel} w`).toBeGreaterThanOrEqual(TAP);
      }
      // Prev is disabled on the first file but still a 44 px cell.
      const prev = await page.locator("[data-kbc-rdiff-prev-file]").boundingBox();
      expect(prev!.height).toBeGreaterThanOrEqual(TAP);
    });

    test("the files toggle keeps its name and opens the file drawer", async ({ page }) => {
      await openDiff(page, size);
      const toggle = page.locator("[data-kbc-rdiff-files-toggle]");
      await expect(toggle).toHaveAttribute("aria-label", "jump to file");
      await expect(toggle).toContainText(/\d+\/\d+/);
      await toggle.click();
      await expect(page.locator("[data-kbc-drawer]")).toBeVisible();
    });

    test("More holds Patchset, Context, Changed|All, Hide noise, Lanes, Drafts, Tour and Help; every row but Patchset acts", async ({ page }) => {
      await openDiff(page, size);
      await openMore(page);
      const sheet = page.getByRole("dialog", { name: "Review diff options" });
      await expect(sheet.locator("[data-kbc-rdiff-ps]")).toBeVisible();
      await expect(sheet.locator("[data-kbc-rdiff-psw]")).toBeVisible();
      await expect(sheet.locator('[data-kbc-rdiff-files-mode="changed"]')).toBeVisible();
      await expect(sheet.locator('[data-kbc-rdiff-files-mode="all"]')).toBeVisible();
      await expect(sheet.locator("[data-kbc-rdiff-tour-start]")).toBeVisible();
      await expect(sheet.locator("[data-kbc-rdiff-help]")).toBeVisible();

      // Changed | All: a row that flips its pressed state and keeps the sheet open.
      await sheet.locator('[data-kbc-rdiff-files-mode="all"]').click();
      await expect(sheet.locator('[data-kbc-rdiff-files-mode="all"]')).toHaveAttribute("aria-pressed", "true");
      await expect(sheet.locator('[data-kbc-rdiff-files-mode="changed"]')).toHaveAttribute("aria-pressed", "false");
      await sheet.locator('[data-kbc-rdiff-files-mode="changed"]').click();
      await expect(sheet.locator('[data-kbc-rdiff-files-mode="changed"]')).toHaveAttribute("aria-pressed", "true");

      // Context: a select at 16 px that writes ?ctx=.
      const ctx = sheet.locator("[data-kbc-rdiff-ctx]");
      expect(await ctx.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(16);
      expect((await ctx.boundingBox())!.height).toBeGreaterThanOrEqual(TAP);
      await ctx.selectOption("10");
      await expect(page).toHaveURL(/ctx=10/);

      // Hide noise: the row is a toggle that flips its hook value and keeps the sheet open.
      const noise = sheet.locator("[data-kbc-rdiff-noise]");
      await expect(noise).toHaveAttribute("data-kbc-rdiff-noise", "shown");
      await noise.click();
      await expect(sheet.locator("[data-kbc-rdiff-noise]")).toHaveAttribute("data-kbc-rdiff-noise", "collapsed");

      // Lanes: a select that writes ?overlay=.
      await sheet.locator("[data-kbc-rdiff-overlay-select]").selectOption("findings");
      await expect(page).toHaveURL(/overlay=findings/);

      // Drafts toggles the tray and closes the sheet.
      await sheet.locator("[data-kbc-rdiff-drafts-toggle]").click();
      await expect(page.locator("[data-kbc-rdiff-drafts]")).toBeVisible();
      await page.locator("[data-kbc-rdiff-drafts-close]").click();
      await expect(page.locator("[data-kbc-rdiff-drafts]")).toHaveCount(0);

      // Tour: starting it turns the row into Exit.
      await openMore(page);
      await page.locator("[data-kbc-rdiff-tour-start]").click();
      await openMore(page);
      await expect(page.locator("[data-kbc-rdiff-tour-exit]")).toBeVisible();
      await page.locator("[data-kbc-rdiff-tour-exit]").click();

      // Help opens the keyboard sheet.
      await openMore(page);
      await page.locator("[data-kbc-rdiff-help]").click();
      await expect(page.getByRole("dialog", { name: "keyboard shortcuts" })).toBeVisible();
      console.log(`PH2CREVDIFF-STATE after More test: ${await diffState(page)}`);
    });

    test("file head is one row with the path tail visible; collapse, viewed and More are 44 px cells", async ({ page }) => {
      await openDiff(page, size);
      const head = page.locator("[data-kbc-rdiff-section]").first();
      const hb = await head.boundingBox();
      expect(hb!.height, `${sz} head height`).toBeLessThanOrEqual(48);
      const path = await box(page, ".kbc-rdiff__section-path--phone");
      expect(path.width, `${sz} path width`).toBeGreaterThanOrEqual(120);
      for (const sel of [
        "[data-kbc-rdiff-collapse]",
        "[data-kbc-review-viewed]",
        "[data-kbc-rdiff-section-more]",
      ]) {
        const loc = page.locator(sel).first();
        // The checkbox sits inside a label cell; measure the cell.
        const target = sel === "[data-kbc-review-viewed]" ? loc.locator("xpath=..") : loc;
        const b = await target.boundingBox();
        expect(b, sel).not.toBeNull();
        expect(b!.height, `${sz} ${sel} h`).toBeGreaterThanOrEqual(TAP);
        expect(b!.width, `${sz} ${sel} w`).toBeGreaterThanOrEqual(TAP);
      }
      // Start truncation: the box clips at the START (rtl), so the file name is what stays.
      const dir = await page.locator(".kbc-rdiff__section-path--phone").first().evaluate((el) => getComputedStyle(el).direction);
      expect(dir).toBe("rtl");
      await expect(page.locator("[data-kbc-rdiff-focus]")).toHaveCount(0);
      await expect(page.locator("[data-kbc-rdiff-file-legend-btn]")).toHaveCount(0);
    });

    test("file head More holds Focus and the legend", async ({ page }) => {
      await openDiff(page, size);
      await page.locator("[data-kbc-rdiff-section-more]").first().click();
      const sheet = page.getByRole("dialog", { name: "File actions" });
      await expect(sheet.locator("[data-kbc-rdiff-focus]")).toBeVisible();
      await expect(sheet.locator("[data-kbc-rdiff-file-legend]")).toBeVisible();
      await sheet.locator("[data-kbc-rdiff-focus]").click();
      await expect(page).toHaveURL(/\/diff\/.*feature_x\.rs/);
      // Let the single-file view finish loading before the page goes away (a torn-down in-flight load
      // is not what this test is about).
      await expect(page.locator(`[data-kbc-rdiff-file="feature_x.rs"] .kbc-diff__line`).first()).toBeVisible({ timeout: 20_000 });
    });

    test("tapping a line shows a 44 px New/Old pill that opens the composer with 16 px inputs and 44 px actions", async ({ page }) => {
      await coarse(page);
      await openDiff(page, size);
      const line = page.locator(`[data-kbc-rdiff-file="feature_x.rs"] .kbc-diff__line`).first();
      await expect(line, await diffState(page)).toBeVisible({ timeout: 20_000 }).catch(async (e) => {
        throw new Error(`${e.message}\nDOM: ${await diffState(page)}`);
      });
      await line.click();
      const pill = page.locator("[data-kbc-diff-pill]");
      await expect(pill).toBeVisible();
      for (const side of ["new", "old"]) {
        const b = pill.locator(`[data-kbc-diff-pill-side="${side}"]`);
        if ((await b.count()) === 0) continue; // an added line has no old side
        const bb = await b.boundingBox();
        expect(bb!.height).toBeGreaterThanOrEqual(TAP);
        expect(bb!.width).toBeGreaterThanOrEqual(TAP);
      }
      // The pill never leaves the viewport (the first line is the clip case).
      const pb = (await pill.boundingBox())!;
      expect(pb.y).toBeGreaterThanOrEqual(0);
      expect(pb.x + pb.width).toBeLessThanOrEqual(size.width + 1);
      await pill.locator('[data-kbc-diff-pill-side="new"]').click();
      await expect(page.locator("[data-kbc-review-composer]")).toBeVisible();
      const body = page.locator("[data-kbc-review-composer-body]");
      expect(await body.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(16);
      const intent = page.locator("[data-kbc-review-composer-intent]");
      expect(await intent.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(16);
      for (const sel of ["[data-kbc-review-composer-submit]", "[data-kbc-review-composer-cancel]", '[data-kbc-review-composer-mode-btn="question"]']) {
        const b = await box(page, sel);
        expect(b.height, `${sz} ${sel}`).toBeGreaterThanOrEqual(TAP);
      }
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
    });

    test("a refused review write keeps its caption and disables the finding submit on a phone", async ({ page }) => {
      await page.route("**/api/identity", async (route) => {
        const upstream = await route.fetch();
        const body = (await upstream.json()) as Record<string, unknown>;
        await route.fulfill({ response: upstream, json: { ...body, review_mutations_admitted: false } });
      });
      await coarse(page);
      await openDiff(page, size);
      await page.locator(`[data-kbc-rdiff-file="feature_x.rs"] .kbc-diff__line`).first().click();
      await page.locator('[data-kbc-diff-pill-side="new"]').click();
      const finding = page.locator('[data-kbc-review-composer-mode-btn="finding"]');
      await expect(finding, "finding mode is offered on every diff composer").toHaveCount(1);
      await finding.click();
      await expect(page.locator("[data-kbc-review-composer-finding-admit-hint]")).toBeVisible();
      await expect(page.locator("[data-kbc-review-composer-submit-finding]")).toBeDisabled();
    });

    test("a draft lands in the tray, whose buttons are 44 px", async ({ page }) => {
      await coarse(page);
      await openDiff(page, size);
      await page.locator(`[data-kbc-rdiff-file="feature_x.rs"] .kbc-diff__line`).first().click();
      await page.locator('[data-kbc-diff-pill-side="new"]').click();
      await page.locator("[data-kbc-review-composer-body]").fill("phone draft");
      await page.locator("[data-kbc-review-composer-submit]").click();
      // Submitting a draft opens the tray on its own; open it through More only when it is not already up.
      const tray = page.locator("[data-kbc-rdiff-drafts]");
      if ((await tray.count()) === 0) {
        await openMore(page);
        await page.locator("[data-kbc-rdiff-drafts-toggle]").click();
      }
      await expect(tray).toBeVisible();
      await expect(page.locator("[data-kbc-rdiff-draft]")).toHaveCount(1);
      for (const sel of ["[data-kbc-rdiff-drafts-close]", "[data-kbc-rdiff-drafts-publish]"]) {
        const b = await box(page, sel);
        expect(b.height, `${sz} ${sel}`).toBeGreaterThanOrEqual(TAP);
      }
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
    });
  });
}

test("the More sheet closes on Escape", async ({ page }) => {
  test.skip(reviewId === null, "no review could be created");
  await openDiff(page, SIZES[1]);
  await openMore(page);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "Review diff options" })).toBeHidden();
});

// A three-file review with a deep path and a long middle file: the pinned head, the start-truncated path
// (its tail is what shows) and the head More sheet over LATER sections (each section is an isolated
// stacking context, so the sheet has to live outside it).
const BRANCH = "e2e-ph2-rdiff-multi";
const FIRST = "a_ph2.rs";
const LONG_DIR = "deep/nested/directories/for/a/very/long/review/path";
const LONG = `${LONG_DIR}/b_ph2_long_file_name_marker.rs`;
const LAST = "c_ph2.rs";
let multiId: number | null = null;

function git(args: string[], input?: string, env: Record<string, string> = {}): string {
  return execFileSync("git", ["-C", REPO_DIR, ...args], {
    encoding: "utf-8",
    input,
    env: { ...process.env, ...env },
    stdio: ["pipe", "pipe", "ignore"],
  }).trim();
}
function tryGit(args: string[]): void {
  try {
    git(args);
  } catch {
    // best-effort cleanup
  }
}

/// Commit the three fixture files onto BRANCH with git plumbing and a throwaway index: the shared fixture
/// repo's working tree and HEAD are never touched, so a spec running in another worker cannot see a half
/// checked-out tree.
function seedBranch(files: Record<string, string>): void {
  const idx = join(REPO_DIR, ".git", "ph2-rdiff-index");
  const env = { GIT_INDEX_FILE: idx };
  git(["read-tree", "main"], undefined, env);
  for (const [path, body] of Object.entries(files)) {
    const blob = git(["hash-object", "-w", "--stdin"], body);
    git(["update-index", "--add", "--cacheinfo", `100644,${blob},${path}`], undefined, env);
  }
  const tree = git(["write-tree"], undefined, env);
  const commit = git(["commit-tree", tree, "-p", "main", "-m", "e2e phone review diff multi fixture"], undefined, {
    GIT_AUTHOR_NAME: "e2e",
    GIT_AUTHOR_EMAIL: "e2e@example.invalid",
    GIT_COMMITTER_NAME: "e2e",
    GIT_COMMITTER_EMAIL: "e2e@example.invalid",
  });
  git(["update-ref", `refs/heads/${BRANCH}`, commit]);
  rmSync(idx, { force: true });
}

test.describe("review diff phone, several files", () => {
  test.beforeAll(async ({ playwright }) => {
    if (!REPO_DIR) return;
    tryGit(["branch", "-D", BRANCH]);
    const long = Array.from({ length: 400 }, (_, i) => `fn ph2_long_line_${i}() -> i32 { ${i} }`).join("\n");
    seedBranch({
      [FIRST]: "fn ph2_first() -> i32 { 1 }\n",
      [LONG]: `${long}\n`,
      [LAST]: "fn ph2_last() -> i32 { 3 }\n",
    });
    const request = await playwright.request.newContext();
    try {
      multiId = await createReview(request, "phone2 review diff multi", BRANCH);
    } catch {
      multiId = null;
    }
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    if (multiId !== null) {
      const request = await playwright.request.newContext();
      await request.delete(`${BASE}/api/reviews/${multiId}`).catch(() => undefined);
      await request.dispose();
    }
    if (REPO_DIR) tryGit(["branch", "-D", BRANCH]);
  });

  async function openMulti(page: Page, size: Size): Promise<void> {
    test.skip(multiId === null, "no multi-file review could be created");
    await page.setViewportSize(size);
    await page.goto(`${BASE}/r/${REPO_NAME}/~reviews/${multiId}/diff`);
    await expect(page.locator("[data-kbc-rdiff-file]")).toHaveCount(3, { timeout: 15_000 });
  }

  for (const size of SIZES) {
    const sz = `${size.width}x${size.height}`;

    test(`${sz}: a long path is clipped at the start so its tail shows; the head pins under the toolbar when scrolled`, async ({ page }) => {
      await openMulti(page, size);
      const section = page.locator(`[data-kbc-rdiff-file="${LONG}"]`);
      await section.scrollIntoViewIfNeeded();
      await expect(section.getByText("ph2_long_line_399").first()).toBeAttached({ timeout: 15_000 });
      const clip = section.locator(".kbc-rdiff__section-path--phone");
      const m = await clip.evaluate((el) => {
        const bdi = el.querySelector("bdi")!.getBoundingClientRect();
        const box = el.getBoundingClientRect();
        return { sw: el.scrollWidth, cw: el.clientWidth, bdiLeft: bdi.left, bdiRight: bdi.right, boxLeft: box.left, boxRight: box.right };
      });
      expect(m.cw, `${sz} path box width`).toBeGreaterThanOrEqual(120);
      expect(m.sw, `${sz} the long path overflows its box`).toBeGreaterThan(m.cw);
      expect(m.bdiLeft, `${sz} the START is clipped`).toBeLessThan(m.boxLeft);
      expect(Math.abs(m.bdiRight - m.boxRight), `${sz} the END (file name) is visible`).toBeLessThanOrEqual(4);

      // Scroll well into the long file: its head pins at the toolbar's bottom edge.
      await page.evaluate((p) => {
        const sec = document.querySelector(`[data-kbc-rdiff-file="${p}"]`)!;
        const scroller = sec.closest(".kbc-approute") as HTMLElement;
        scroller.scrollTop += sec.getBoundingClientRect().top - scroller.getBoundingClientRect().top + 1500;
      }, LONG);
      await expect
        .poll(async () =>
          page.evaluate((p) => {
            const tb = document.querySelector("[data-kbc-rdiff-toolbar]")!.getBoundingClientRect();
            const hd = document.querySelector(`[data-kbc-rdiff-file="${p}"] [data-kbc-rdiff-section]`)!.getBoundingClientRect();
            return Math.abs(hd.top - tb.bottom) <= 1.5;
          }, LONG),
        )
        .toBe(true);
    });

    test(`${sz}: the file head More sheet sits above later sections; Focus and the scrim both work`, async ({ page }) => {
      await openMulti(page, size);
      await page.locator(`[data-kbc-rdiff-section-more="${FIRST}"]`).click();
      const sheet = page.getByRole("dialog", { name: "File actions" });
      await expect(sheet).toBeVisible();
      const panel = (await sheet.boundingBox())!;
      // Every probe point inside the panel (top, middle, bottom) hits the sheet, not a diff line of a later section.
      for (const fy of [0.1, 0.5, 0.9]) {
        const hit = await page.evaluate(
          ([x, y]) => !!document.elementFromPoint(x, y)?.closest('[role="dialog"]'),
          [panel.x + panel.width / 2, panel.y + panel.height * fy],
        );
        expect(hit, `${sz} sheet hit at ${fy}`).toBe(true);
      }
      // The scrim above the panel is on top of the stream too.
      const scrimHit = await page.evaluate(([x, y]) => !!document.elementFromPoint(x, y)?.closest("[data-kb-scrim]"), [size.width / 2, 4]);
      expect(scrimHit, `${sz} scrim covers the page`).toBe(true);
      await page.mouse.click(size.width / 2, 4);
      await expect(sheet).toBeHidden();

      await page.locator(`[data-kbc-rdiff-section-more="${FIRST}"]`).click();
      await page.getByRole("dialog", { name: "File actions" }).locator("[data-kbc-rdiff-focus]").click();
      await expect(page).toHaveURL(/\/diff\/.*a_ph2\.rs/);
    });
  }
});
