import { test, type Page } from "@playwright/test";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { FEATURE_FILE, KNOWN_FILE } from "./fixture-repo";
import { SIZES, answer, attachAggregate, createReview, noHorizontalOverflow, probeSurface, sweepTargets, type Region } from "./phone2-probe";

// PHUI2 unit 0b - review probe (kb-code): the review inbox, the Room (Report and Files tabs) and the
// full-page review diff. Answers Q13 (Room chrome before the Report body; the diff's sticky total).
// Fixture: one review of feature-x against main created through the API, plus a best-effort manual
// finding; a second patchset is NOT seeded (it needs a new commit on the shared fixture repo), so the
// patchset-dependent rows are null. Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

let reviewId: number | null = null;
let findingSeeded = false;
test.beforeAll(async ({ playwright }) => {
  if (!REPO_DIR) return;
  const request = await playwright.request.newContext();
  try {
    reviewId = await createReview(request, "phone2 probe review");
    const f = await request.post(`${BASE}/api/reviews/${reviewId}/findings`, {
      data: { slug: "f-phone2-probe", severity: "concern", title: "phone2 probe finding", body: "A finding seeded for the phone probe.", path: FEATURE_FILE, line: 1 },
    });
    findingSeeded = f.ok();
  } catch {
    reviewId = null;
  }
  console.log(`PHUI2-PROBE seed review: review=${reviewId ?? "null"} finding=${findingSeeded ? "ok" : "null"} second-patchset=null`);
  await request.dispose();
});

test.afterAll(async ({ playwright }) => {
  if (reviewId === null) return;
  const request = await playwright.request.newContext();
  await request.delete(`${BASE}/api/reviews/${reviewId}`).catch(() => undefined);
  await request.dispose();
});

const goto = (path: string, ready = ".kbc-topbar") => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}${path}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};
const TOP: Record<string, Region> = { topbar: { sel: ".kbc-topbar" } };

test("review: inbox (~reviews)", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "c-reviews",
    open: goto(`/r/${REPO_NAME}/~reviews`, ".kbc-reviews__start"),
    regions: { ...TOP, "start button": { sel: ".kbc-reviews__start" }, rows: { sel: ".kbc-reviews li, .kbc-reviews__row", all: true }, main: { sel: "#main, main" } },
  });
});

const ROOM: Record<string, Region> = {
  ...TOP,
  back: { sel: ".kbc-review__back" },
  title: { sel: "[data-kbc-review-title]" },
  "view tabs": { sel: "[data-kbc-review-view-tabs]" },
  "view tab buttons": { sel: "[data-kbc-review-view-tabs] [role=tab]", all: true },
  hero: { sel: "[data-kbc-room-hero]" },
  "report panel": { sel: "[data-kbc-report-panel]" },
  "files panel": { sel: "[data-kbc-review-files]" },
  "threads toggle": { sel: "[data-kbc-review-sheet-toggle]" },
  findings: { sel: "[data-kbc-finding]", all: true },
};

test("review: Room Report tab, Q13 chrome before the body", async ({ page }, info) => {
  test.skip(reviewId === null, "no review could be created");
  await probeSurface(page, info, {
    surface: "c-room-report",
    open: goto(`/r/${REPO_NAME}/~reviews/${reviewId}`, "[data-kbc-review-title]"),
    regions: ROOM,
    after: async (p, size) => {
      const sz = `${size.width}x${size.height}`;
      const m = await p.evaluate(() => {
        const y = (sel: string) => {
          const e = document.querySelector(sel);
          return e ? Math.round(e.getBoundingClientRect().top) : null;
        };
        const bodyEl = document.querySelector("[data-kbc-report-panel], [data-kbc-review-files]");
        return { topbarBottom: Math.round(document.querySelector(".kbc-topbar")?.getBoundingClientRect().bottom ?? 0), title: y("[data-kbc-review-title]"), tabs: y("[data-kbc-review-view-tabs]"), hero: y("[data-kbc-room-hero]"), body: bodyEl ? Math.round(bodyEl.getBoundingClientRect().top) : null, vh: window.innerHeight };
      });
      answer(13, `kb-code ${sz} Room (Report): title top ${m.title} | view tabs top ${m.tabs} | hero top ${m.hero} | body (first panel) top ${m.body} of viewport ${m.vh} -> chrome before the body ${m.body}px (Spine bottom ${m.topbarBottom})`);
      const small = await sweepTargets(p, "#main, main");
      console.log(`PHUI2-PROBE sweep c-room-report ${sz} ${small.length} boxes under 44: ${small.slice(0, 12).map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
      console.log(`PHUI2-PROBE overflow c-room-report ${sz} ${await noHorizontalOverflow(p)}`);
    },
  });
});

test("review: Room Files tab", async ({ page }, info) => {
  test.skip(reviewId === null, "no review could be created");
  await probeSurface(page, info, {
    surface: "c-room-files",
    open: async (p) => {
      await goto(`/r/${REPO_NAME}/~reviews/${reviewId}`, "[data-kbc-review-title]")(p);
      await p.locator('[data-kbc-review-view="files"]').click().catch(() => undefined);
      await p.waitForTimeout(500);
    },
    regions: ROOM,
  });
});

test("review: full-page diff, Q13 sticky total", async ({ page }, info) => {
  test.skip(reviewId === null, "no review could be created");
  await probeSurface(page, info, {
    surface: "c-review-diff",
    open: goto(`/r/${REPO_NAME}/~reviews/${reviewId}/diff`, "[data-kbc-rdiff]"),
    regions: {
      ...TOP,
      back: { sel: ".kbc-rdiff__back" },
      toolbar: { sel: ".kbc-rdiff__toolbar" },
      "files toggle": { sel: "[data-kbc-rdiff-files-toggle]" },
      sections: { sel: "[data-kbc-rdiff-file]", all: true },
      "section heads": { sel: ".kbc-rdiff__section-head", all: true },
    },
    after: async (p, size) => {
      const sz = `${size.width}x${size.height}`;
      const m = await p.evaluate(() => {
        const sticky: { sel: string; top: number; h: number; pos: string }[] = [];
        for (const e of document.querySelectorAll<HTMLElement>(".kbc-topbar, .kbc-rdiff__toolbar, .kbc-rdiff__section-head, .kbc-rdiff__back, [data-kbc-rdiff] *")) {
          const cs = getComputedStyle(e);
          if (cs.position === "sticky" || cs.position === "fixed") {
            const r = e.getBoundingClientRect();
            if (r.height > 0) sticky.push({ sel: `${e.tagName.toLowerCase()}.${[...e.classList].slice(0, 1).join(".")}`, top: Math.round(r.top), h: Math.round(r.height), pos: cs.position });
          }
        }
        return sticky.slice(0, 8);
      });
      const total = m.reduce((a, s) => a + s.h, 0);
      answer(13, `kb-code ${sz} review diff sticky/fixed boxes: ${m.map((s) => `${s.sel} ${s.pos} top=${s.top} h=${s.h}`).join("; ") || "none"} | sum of heights ${total}px`);
    },
  });
});

test("review: the reader's review-bound file (null when no review comment)", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "c-review-file",
    open: goto(`/r/${REPO_NAME}/${KNOWN_FILE}`, ".kbc-codeview"),
    regions: { ...TOP, "review chip": { sel: "[data-kbc-current-review], .kbc-currentreview" } },
    sizes: [SIZES[0]],
  });
});

test("kb-code review probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
