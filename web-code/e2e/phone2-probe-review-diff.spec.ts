import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "@playwright/test";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { SIZES, createReview, probeSurface, type Row } from "./phone2-probe";

// PH2CREVDIFF - the CREV-DIFF rows of phone2-caps.json become assertions: the chrome of the full-page review
// diff (back, files toggle, toolbar, the first file head) is held at `enforced`, plus the sticky total (the
// bottom edge of the first file head at rest: Spine + toolbar + head). `sections` depends on how big the
// seeded diff is, so it stays a measurement. Soft, so one run reports every row that is over its cap. The
// measured numbers are printed as `PH2CREVDIFF-MEASURED` lines so a cap can be lowered to what CI saw.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

type CapRow = {
  surface?: string;
  id?: string;
  size: string;
  region?: string;
  owner: string;
  enforced: { h?: number; w?: number; y?: number } | null;
};
const CAPS: CapRow[] = (JSON.parse(readFileSync(resolve(__dirname, "phone2-caps.json"), "utf8")) as { rows: CapRow[] }).rows;
const CHROME = new Set(["back", "files toggle", "toolbar", "section heads"]);

let reviewId: number | null = null;

test.beforeAll(async ({ playwright }) => {
  if (!REPO_DIR) return;
  const request = await playwright.request.newContext();
  try {
    reviewId = await createReview(request, "phone2 probe review diff");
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

test("review diff chrome is held at the CREV-DIFF caps", async ({ page }, info) => {
  test.skip(reviewId === null, "no review could be created");
  const stickyY: Record<string, number> = {};
  const rows: Row[] = await probeSurface(page, info, {
    surface: "c-review-diff-hold",
    open: async (p) => {
      await p.goto(`${BASE}/r/${REPO_NAME}/~reviews/${reviewId}/diff`);
      await p.locator("[data-kbc-rdiff-file]").first().waitFor({ state: "visible", timeout: 20_000 });
    },
    regions: {
      back: { sel: "[data-kbc-rdiff-back]" },
      toolbar: { sel: "[data-kbc-rdiff-toolbar]" },
      "files toggle": { sel: "[data-kbc-rdiff-files-toggle]" },
      "section heads": { sel: "[data-kbc-rdiff-section]" },
    },
    after: async (p, size) => {
      stickyY[`${size.width}x${size.height}`] = await p.evaluate(
        () => Math.round(document.querySelector("[data-kbc-rdiff-section]")!.getBoundingClientRect().bottom),
      );
    },
  });
  for (const size of SIZES) {
    const sz = `${size.width}x${size.height}`;
    const measured = rows
      .filter((r) => r.size === sz && r.keyboard === "closed" && r.box)
      .map((r) => `${r.region}=${r.box!.w}x${r.box!.h}`)
      .join(" ");
    console.log(`PH2CREVDIFF-MEASURED ${sz} ${measured} sticky-total-y=${stickyY[sz]}`);
    for (const cap of CAPS.filter((c) => c.surface === "c-review-diff" && c.size === sz && c.owner === "CREV-DIFF" && c.region && CHROME.has(c.region) && c.enforced)) {
      const b = rows.find((r) => r.size === sz && r.keyboard === "closed" && r.region === cap.region)?.box;
      if (!b) continue;
      if (cap.enforced?.h !== undefined) expect.soft(b.h, `${sz} ${cap.region} h`).toBeLessThanOrEqual(cap.enforced.h);
      if (cap.enforced?.w !== undefined) expect.soft(b.w, `${sz} ${cap.region} w`).toBeLessThanOrEqual(cap.enforced.w);
    }
    const total = CAPS.find((c) => c.id === "review-diff-sticky-total" && c.size === sz && c.enforced?.y !== undefined);
    if (total) expect.soft(stickyY[sz], `${sz} sticky total y`).toBeLessThanOrEqual(total.enforced!.y!);
  }
});
