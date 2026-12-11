import { test, expect, type Page } from "@playwright/test";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { FEATURE_FILE, KNOWN_FILE } from "./fixture-repo";
import {
  BASELINE_PATH,
  CAPS_PATH,
  PREFIX,
  SIZES,
  TOPBAR_SEEDS,
  assertCaps,
  attachAggregate,
  boxOf,
  capsWithinBaseline,
  createReview,
  loadRun,
  probeSurface,
  readRowSet,
  rowsOf,
  seedPresence,
  seedQuietSpine,
  seedTrailRecording,
  sizeLabel,
  visibleTopbarSeeds,
  type Region,
  type Row,
  type RowSet,
} from "./desk-probe";

// DESKUI unit DK-U0p - the desktop layout probe (kb-code). Every surface is read at 1280x720 and
// 1920x1080 (fine pointer, Chromium). Rows print as `DESKUI0-PROBE ...`, one JSON line per case, and are
// compared with desk-caps.json at the end of this file. Regions use existing classes and data-* only; a
// selector that does not exist reports null and never fails a case unless the region is flagged `must`.
// The review, Room and diff data come from `createReview` (phone2-probe.ts), FEATURE_FILE and KNOWN_FILE.

test.use({ viewport: SIZES[0], hasTouch: false });
test.beforeEach(({ browserName }) => {
  test.skip(browserName !== "chromium", "desktop probe is Chromium only");
});

let reviewId: number | null = null;
test.beforeAll(async ({ playwright }) => {
  if (!REPO_DIR) return;
  const request = await playwright.request.newContext();
  try {
    reviewId = await createReview(request, "desk probe review");
    await request.post(`${BASE}/api/reviews/${reviewId}/findings`, {
      data: { slug: "f-desk-probe", severity: "concern", title: "desk probe finding", body: "A finding seeded for the desktop probe.", path: FEATURE_FILE, line: 1 },
    });
  } catch {
    reviewId = null;
  }
  console.log(`${PREFIX} seed review=${reviewId ?? "null"}`);
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  if (reviewId === null) return;
  const request = await playwright.request.newContext();
  await request.delete(`${BASE}/api/reviews/${reviewId}`).catch(() => undefined);
  await request.dispose();
});

const SPINE: Record<string, Region> = {
  topbar: { sel: ".kbc-topbar", must: true },
  "topbar children": { sel: ".kbc-topbar > *", all: true },
  "repo pill": { sel: ".kbc-repopill" },
  "ref chip": { sel: ".kbc-refchip, [data-kbc-refchip]" },
  search: { sel: ".kbc-topbar__search" },
  "icon buttons": { sel: ".kbc-topbar .kbc-iconbtn", all: true },
  "presence chip": { sel: "[data-kbc-topbar-presence]" },
  "trail indicator": { sel: "[data-kbc-trail-indicator]" },
};
const PAGEHEAD: Record<string, Region> = {
  "page header": { sel: ".kbc-pageheader, [data-kbc-pageheader]" },
  "meta line": { sel: ".kbc-metaline, [data-kbc-metaline]" },
};
const CHROME = ".kbc-topbar";

const goto = (path: string, ready = ".kbc-topbar") => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}${path}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};

// ---------------------------------------------------------------- the pure self-test

test.describe("desk-probe self-test (pure, no browser)", () => {
  const box = (w: number, h: number) => ({ x: 0, y: 0, w, h });
  const row = (region: string, b: ReturnType<typeof box> | null, boxes?: ReturnType<typeof box>[]): Row => ({
    surface: "s",
    size: "1280x720",
    region,
    box: b,
    ...(boxes ? { boxes } : {}),
  });
  const caps: RowSet = { version: 1, rows: [row("a", box(100, 44)), row("b", box(50, 30)), row("c", null), row("d", box(10, 20), [box(10, 20), box(8, 24)])] };

  test("a run equal to the caps passes; a region the caps never held (null) may exist", () => {
    expect(assertCaps([row("a", box(100, 44)), row("b", box(50, 30)), row("c", box(5, 5)), row("d", box(10, 20), [box(10, 20), box(8, 24)])], caps)).toEqual([]);
  });
  test("a row above its cap fails, on h and on w and on the largest of an all-row", () => {
    const v = assertCaps([row("a", box(100, 45)), row("b", box(51, 30)), row("c", null), row("d", box(10, 20), [box(10, 20), box(8, 25)])], caps);
    expect(v).toHaveLength(3);
    expect(v.join("\n")).toMatch(/a: h 45 above cap 44/);
    expect(v.join("\n")).toMatch(/b: w 51 above cap 50/);
    expect(v.join("\n")).toMatch(/d: h 25 above cap 24/);
  });
  test("a row missing from the run, and a region that vanished, fail", () => {
    const v = assertCaps([row("a", null), row("c", null), row("d", box(10, 20), [box(10, 20)])], caps);
    expect(v.join("\n")).toMatch(/a: region absent/);
    expect(v.join("\n")).toMatch(/b: row missing/);
    expect(v).toHaveLength(2);
  });
  test("caps may only be lowered against the baseline", () => {
    const base: RowSet = { version: 1, rows: [row("a", box(100, 44)), row("b", box(50, 30))] };
    expect(capsWithinBaseline({ version: 1, rows: [row("a", box(100, 40)), row("b", box(50, 30))] }, base)).toEqual([]);
    expect(capsWithinBaseline({ version: 1, rows: [row("a", box(100, 45))] }, base)).toHaveLength(1);
    expect(capsWithinBaseline({ version: 1, rows: [row("z", box(1, 1))] }, base)).toHaveLength(1);
    expect(capsWithinBaseline({ version: 1, rows: [row("a", null)] }, base)).toHaveLength(1);
  });
});

// ---------------------------------------------------------------- pages

for (const [name, path, ready, extra] of [
  ["home", "/", ".kbc-home-card__name", { "first card": { sel: ".kbc-home-card", must: true } }],
  ["inbox", "/~inbox", ".kbc-topbar", {}],
  ["collections", `/r/${REPO_NAME}/~collections`, ".kbc-topbar", {}],
  ["settings", "/~settings", ".kbc-topbar", {}],
] as const) {
  test(`page: ${name}`, async ({ page }) => {
    await seedQuietSpine(page);
    await probeSurface(page, test.info(), { surface: name, open: goto(path, ready), regions: { ...SPINE, ...PAGEHEAD, ...extra }, controlsRoot: CHROME });
  });
}

test("search page", async ({ page }) => {
  await seedQuietSpine(page);
  await probeSurface(page, test.info(), {
    surface: "search",
    open: goto("/search?q=fixture", ".kbc-searchpage__input"),
    regions: {
      ...SPINE,
      ...PAGEHEAD,
      head: { sel: ".kbc-searchpage__head" },
      input: { sel: ".kbc-searchpage__input" },
      "first row": { sel: ".kbc-searchpage [role=option], .kbc-searchpage li" },
    },
    controlsRoot: CHROME,
  });
});

test("omnibox open", async ({ page }) => {
  await seedQuietSpine(page);
  await probeSurface(page, test.info(), {
    surface: "omnibox",
    open: async (p) => {
      await goto(`/r/${REPO_NAME}`)(p);
      // The desktop Spine has no `.kbc-topbar__search` button; the box opens on this event (Ctrl+K does the same).
      await p.evaluate(() => window.dispatchEvent(new CustomEvent("kbc:omnibox.open")));
      await p.locator(".kbc-omnibox").waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
    },
    regions: {
      ...SPINE,
      dialog: { sel: ".kbc-omnibox", must: true },
      head: { sel: ".kbc-omnibox__head", must: true },
      input: { sel: ".kbc-omnibox__input", must: true },
      "repo chip": { sel: ".kbc-omnibox__repo" },
      "key legend": { sel: ".kbc-omnibox__keys" },
      "first row": { sel: ".kbc-omnibox__body [role=option]" },
    },
    controlsRoot: ".kbc-omnibox",
  });
});

test("reader (file)", async ({ page }) => {
  await seedQuietSpine(page);
  await probeSurface(page, test.info(), {
    surface: "reader",
    open: goto(`/r/${REPO_NAME}/${KNOWN_FILE}`, ".kbc-codeview"),
    regions: {
      ...SPINE,
      "code view": { sel: ".kbc-codeview" },
      panes: { sel: ".kbc-reader__pane", all: true },
      breadcrumbs: { sel: ".kbc-breadcrumbs, [data-kbc-breadcrumbs]" },
      "sticky context": { sel: ".kbc-stickyctx, [data-kbc-sticky-context]" },
    },
    controlsRoot: CHROME,
  });
});

test("spine with presence and trail-recording seeds", async ({ page }) => {
  await seedPresence(page, REPO_NAME);
  await seedTrailRecording(page);
  await probeSurface(page, test.info(), {
    surface: "spine-seeded",
    open: async (p) => {
      await goto(`/r/${REPO_NAME}/${KNOWN_FILE}`, ".kbc-codeview")(p);
      for (const sel of TOPBAR_SEEDS) await expect(p.locator(sel).first(), `seeded chip ${sel}`).toBeVisible({ timeout: 20_000 });
      expect(await visibleTopbarSeeds(p)).toBe(TOPBAR_SEEDS.length);
    },
    regions: SPINE,
    // DK-CODE-A: the 36 px overflow is fixed (the trail chip is an icon plus a state mark); the surface now
    // holds the no-overflow / controls-inside checks. `doc` keeps the `document` row the caps ratchet reads.
    doc: true,
    controlsRoot: CHROME,
  });
});

// ---------------------------------------------------------------- reviews

test("review inbox (~reviews)", async ({ page }) => {
  await seedQuietSpine(page);
  await probeSurface(page, test.info(), {
    surface: "reviews",
    open: goto(`/r/${REPO_NAME}/~reviews`, ".kbc-reviews__start"),
    regions: { ...SPINE, ...PAGEHEAD, "start button": { sel: ".kbc-reviews__start" }, "first row": { sel: ".kbc-reviews li, .kbc-reviews__row" } },
    controlsRoot: CHROME,
  });
});

test("Room (report)", async ({ page }) => {
  test.skip(reviewId === null, "no review could be created");
  await seedQuietSpine(page);
  await probeSurface(page, test.info(), {
    surface: "room",
    open: goto(`/r/${REPO_NAME}/~reviews/${reviewId}`, "[data-kbc-review-title]"),
    regions: {
      ...SPINE,
      back: { sel: ".kbc-review__back" },
      title: { sel: "[data-kbc-review-title]", must: true },
      "view tabs": { sel: "[data-kbc-review-view-tabs]" },
      "view tab buttons": { sel: "[data-kbc-review-view-tabs] [role=tab]", all: true },
      hero: { sel: "[data-kbc-room-hero]" },
      "report panel": { sel: "[data-kbc-report-panel]" },
      "threads toggle": { sel: "[data-kbc-review-sheet-toggle]" },
    },
    controlsRoot: CHROME,
  });
});

test("review diff", async ({ page }) => {
  test.skip(reviewId === null, "no review could be created");
  await seedQuietSpine(page);
  await probeSurface(page, test.info(), {
    surface: "review-diff",
    open: goto(`/r/${REPO_NAME}/~reviews/${reviewId}/diff`, "[data-kbc-rdiff]"),
    regions: {
      ...SPINE,
      "diff root": { sel: "[data-kbc-rdiff]", must: true },
      back: { sel: ".kbc-rdiff__back" },
      toolbar: { sel: ".kbc-rdiff__toolbar" },
      "files toggle": { sel: "[data-kbc-rdiff-files-toggle]" },
      "first section head": { sel: ".kbc-rdiff__section-head" },
    },
    controlsRoot: CHROME,
  });
});

// ---------------------------------------------------------------- Branches (non-owned regression row)

test("branches (non-owned regression row)", async ({ page }) => {
  await seedQuietSpine(page);
  await probeSurface(page, test.info(), {
    surface: "branches",
    open: goto(`/r/${REPO_NAME}/~branches`, "[data-kbc-branches-hero]"),
    regions: {
      ...SPINE,
      ...PAGEHEAD,
      hero: { sel: "[data-kbc-branches-hero]", must: true },
      "hero name": { sel: "[data-kbc-branches-hero-name]" },
    },
    controlsRoot: CHROME,
  });
});

// ---------------------------------------------------------------- presence rows, stubs, caps

const run = (): Row[] => loadRun();
const MUST: [string, string[]][] = [
  ["home", ["topbar", "first card"]],
  ["reader", ["topbar"]],
  ["room", ["topbar", "title"]],
  ["review-diff", ["topbar", "diff root"]],
  ["branches", ["topbar", "hero"]],
];

test.describe("presence rows", () => {
  for (const [surface, regions] of MUST) {
    test(`${surface}: ${regions.join(", ")} exist at both sizes`, () => {
      const rows = run();
      for (const size of SIZES) {
        for (const region of regions) expect(boxOf(rows, surface, size, region), `${surface} ${sizeLabel(size)} ${region}`).not.toBeNull();
      }
    });
  }
  test("the seeded presence chip and trail indicator render at both sizes", () => {
    const rows = run();
    for (const size of SIZES) {
      expect(boxOf(rows, "spine-seeded", size, "presence chip"), `presence chip ${sizeLabel(size)}`).not.toBeNull();
      expect(boxOf(rows, "spine-seeded", size, "trail indicator"), `trail indicator ${sizeLabel(size)}`).not.toBeNull();
    }
  });
});

test("desk stylesheets reach :root at 1280 and are absent at 390", async ({ page }) => {
  const NAMES = ["shell", "find", "review-room", "review-diff"];
  const read = () =>
    page.evaluate((ns) => ns.map((n) => [n, getComputedStyle(document.documentElement).getPropertyValue(`--desk-${n}`).trim()] as const), NAMES);
  await seedQuietSpine(page);
  await goto("/")(page);
  await page.setViewportSize({ width: 1280, height: 720 });
  expect((await read()).filter(([, v]) => v !== "1").map(([n]) => n), "every desk stub reaches :root at 1280").toEqual([]);
  await page.setViewportSize({ width: 390, height: 760 });
  expect((await read()).filter(([, v]) => v !== "").map(([n]) => n), "no desk stub applies at 390").toEqual([]);
});

test("stored files: caps never above the baseline; the baseline names every surface", () => {
  const baseline = readRowSet(BASELINE_PATH);
  const caps = readRowSet(CAPS_PATH);
  expect(capsWithinBaseline(caps, baseline)).toEqual([]);
  for (const surface of new Set(run().map((r) => r.surface))) {
    expect(rowsOf(baseline, surface).length, `baseline rows for ${surface}`).toBeGreaterThan(0);
    expect(rowsOf(caps, surface).length, `caps rows for ${surface}`).toBeGreaterThan(0);
  }
});

// DK-CODE-A re-scopes this to the PAGE: the Spine's own rows on Branches (repo pill, search, icon buttons) change
// by design in this unit and are held by the caps (which may only go down). Every other row, the page frame
// and the topbar box, still equals the baseline.
const SPINE_ROWS_CHANGED_BY_DESIGN = new Set(["repo pill", "search", "icon buttons"]);
test("non-owned regression row (Branches) equals the baseline", () => {
  const baseline = rowsOf(readRowSet(BASELINE_PATH), "branches").filter((r) => !SPINE_ROWS_CHANGED_BY_DESIGN.has(r.region));
  expect(baseline.length).toBeGreaterThan(0);
  const got = new Map(run().filter((r) => r.surface === "branches").map((r) => [`${r.size} | ${r.region}`, r]));
  for (const b of baseline) {
    const g = got.get(`${b.size} | ${b.region}`);
    expect(g, `branches ${b.size} ${b.region} present`).toBeTruthy();
    expect(g!.box === null, `branches ${b.size} ${b.region} null-ness`).toBe(b.box === null);
    if (b.box && g!.box) {
      expect(Math.abs(g!.box.w - b.box.w), `${b.region} w`).toBeLessThanOrEqual(0.5);
      expect(Math.abs(g!.box.h - b.box.h), `${b.region} h`).toBeLessThanOrEqual(0.5);
    }
  }
});

test("every row is at or under its cap", () => {
  expect(assertCaps(run(), readRowSet(CAPS_PATH))).toEqual([]);
});

test("desktop probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
