import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { ARTIFACT, cleanupPhone2, seedPhone2, type Phone2Seed } from "./fixtures/phone2-fixtures";
import {
  BASELINE_PATH,
  CAPS_PATH,
  PREFIX,
  SIZES,
  assertCaps,
  attachAggregate,
  boxOf,
  capsWithinBaseline,
  layoutStable,
  loadRun,
  probeSurface,
  readRowSet,
  rowsOf,
  sizeLabel,
  type Region,
  type Row,
  type RowSet,
} from "./fixtures/desk-probe";
import {
  CHIP_SELECTORS,
  LONG_USER,
  expectAllChips,
  installIdentity,
  seedAllChips,
  seedLongIdentity,
  seedManyTags,
  seedNoChips,
  seedTerminals,
  visibleChips,
  withBanners,
} from "./fixtures/desk-fixtures";

// DESKUI unit DK-U0p - the desktop layout probe (web). Every surface is read at 1280x720 and 1920x1080
// (fine pointer, Chromium only). Rows print as `DESKUI0-PROBE ...`, one JSON line per case, and are
// compared with fixtures/desk-caps.json at the end of this file (a row above its cap, a row missing, or
// a region that vanished fails). Regions use existing classes and data-* only; a selector that does not
// exist reports null and never fails a case unless the region is flagged `must`.

test.use({ viewport: SIZES[0], hasTouch: false });
test.beforeEach(({ browserName }) => {
  test.skip(browserName !== "chromium", "desktop probe is Chromium only");
});

let seed: Phone2Seed | null = null;
test.beforeAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  seed = await seedPhone2(request).catch(() => null);
  console.log(`${PREFIX} seed missing=${seed ? JSON.stringify(seed.missing) : "all"}`);
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  await cleanupPhone2(request, seed);
  await request.dispose();
});

const SPINE: Record<string, Region> = {
  spine: { sel: ".kb-head", must: true },
  "spine bar": { sel: "[data-kb-spine]" },
  "spine switcher": { sel: '[data-kb-spine-slot="switcher"]' },
  "spine search": { sel: '[data-kb-spine-slot="search"]' },
  "spine right": { sel: '[data-kb-spine-slot="right"]' },
  "spine right children": { sel: '[data-kb-spine-slot="right"] > *', all: true },
  "spine doors": { sel: ".kb-door", all: true },
};
const CHIPS: Record<string, Region> = {
  "spine chips": { sel: CHIP_SELECTORS.join(", "), all: true },
  "spine identity": { sel: "[data-kb-identity]" },
  "daemon banner": { sel: ".kb-daemon-down" },
  "new-build banner": { sel: '[data-testid="new-build-notice"]' },
};
// The Library's own head (LIBFIRST). Its rows of before (a ViewBar, a filter rail, the cards beside it) were dropped
// from the caps with the parts they measured; these start uncapped (a cap row needs a baseline row).
const GALLERY: Record<string, Region> = {
  "library head": { sel: ".kb-lib__head", must: true },
  "library tools": { sel: ".kb-lib__tools" },
  "library add": { sel: ".kb-lib__add" },
  "first document": { sel: ".kb-lib__row" },
  "first card": { sel: ".kb-card" },
};
const READER: Record<string, Region> = {
  "context bar": { sel: ".kb-ctxbar" },
  "context bar children": { sel: ".kb-ctxbar > *", all: true },
  "context bar buttons": { sel: ".kb-ctxbar [data-kb-act]", all: true },
  "reader rail": { sel: ".kb-pinsp", must: true },
  "rail tab strip": { sel: ".kb-pinsp__icons" },
  "rail buttons": { sel: ".kb-pinsp__icons button, .kb-pinsp [data-kb-act^=dock-]", all: true },
  "artifact frame": { sel: ".detail__frame" },
};
const COMMENTS: Record<string, Region> = {
  "comments panel": { sel: ".comments-panel" },
  "comments header": { sel: ".cp__head" },
  composer: { sel: ".cp__compose" },
  "composer actions": { sel: ".cp__compose-actions" },
  // POLISH-WEB: the per-comment action line (one row of icon buttons per comment) and the always-present
  // file-scope composer in its collapsed state. The first is held to ONE line by the `after` check below.
  "row actions": { sel: ".cp__row-actions", all: true },
  "file-scope composer": { sel: ".cp__file-scope" },
};
const TERM_HUB: Record<string, Region> = {
  "hub header": { sel: ".kb-hub__head" },
  "hub filter row": { sel: '[data-testid="hub-chip"]', parent: true },
  "hub rows": { sel: '[data-testid="hub-row"]', all: true },
  launcher: { sel: '[data-testid="hub-new"]' },
  // TERMUI: the page is a tally plus one card per project, with a tools row under them. New regions, so they
  // have no baseline row and start uncapped (a cap row needs a baseline row): the probe prints them, and the
  // bounds that matter are asserted in the terminals cases below.
  "hub tally": { sel: '[data-testid="hub-tally"]' },
  "hub groups": { sel: '[data-testid="hub-group"]', all: true },
  "hub group heads": { sel: ".kb-hub__group-head", all: true },
  "hub tools": { sel: '[data-testid="hub-tools"]' },
};
const TERM_PAGE: Record<string, Region> = {
  "shell bar": { sel: ".kb-termshell__bar" },
  "shell head": { sel: ".kb-termshell__head" },
  "shell tabs": { sel: ".kb-panel__tabs" },
  // DK-TERM-A: the title bar (the old `panel title bar` row measured a 1x1 status line and is gone from the caps).
  "title bar": { sel: '[data-testid="kb-term-bar"]' },
  "xterm view": { sel: "[data-kb-term]", must: true },
  "conv toolbar": { sel: '[data-testid="convview-bar"]' },
  // The side column's own box. TERMUI: with no stored choice it is the 44 px rail at EVERY desktop width (DK-HUB-2
  // drew the rail from 1600 only, and a 25 px handle column below that).
  "hub rail": { sel: ".kb-hubframe__side" },
  // TERMUI: the rail's marks (one per terminal), and the right rail's strip: the tablist plus "Shrink panels".
  // New regions: uncapped, printed for the record.
  "hub rail marks": { sel: '[data-testid="hub-rail-mark"]', all: true },
  "rail strip": { sel: ".kb-panel__strip" },
  "rail shrink": { sel: '[data-testid="term-rail-shrink"]' },
};

const goto = (path: string, ready: string) => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}${path}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};
const CHROME = ".kb-head";

/**
 * The Library's settle: the count under its title is its last late-arriving piece (it rides the docs query), so wait for it, then for every region's box to hold still across animation frames. Replaces the
 * fixed 300 ms sleep that sometimes measured the bar before the count had widened it (the flaky 'folder view bar').
 */
const libraryReady = (regions: Record<string, Region>) => async (page: Page): Promise<void> => {
  await expect(page.locator(".kb-pagehead__meta")).toHaveText(/\d/, { timeout: 20_000 });
  await layoutStable(page, regions);
};

/** A quiet Spine (no chip, no banner) before the surface loads: the baseline never depends on shared daemon state. */
async function quiet(page: Page): Promise<void> {
  await seedNoChips(page);
}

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

// ---------------------------------------------------------------- Library

for (const [name, qs, ready, extra] of [
  ["home-grid", "/?kb=canon&view=grid", ".kb-card", { "first card": { sel: ".kb-card", must: true } }],
  ["folder", "/?kb=canon&folder=pm", ".kb-head", { "folder header": { sel: ".gallery-crumbs" } }],
  [
    "list",
    "/?kb=canon&view=list",
    ".list-row:not(.list-row--head)",
    { "list head": { sel: ".list-row--head" }, "first row": { sel: ".list-row:not(.list-row--head)" } },
  ],
] as const) {
  test(`library: ${name}`, async ({ page }) => {
    await quiet(page);
    const regions = { ...SPINE, ...GALLERY, ...extra };
    await probeSurface(page, test.info(), {
      surface: name,
      open: goto(qs, ready),
      settle: libraryReady(regions),
      regions,
      controlsRoot: CHROME,
    });
  });
}

test("library: many-tag corpus (60 tags)", async ({ page }) => {
  await quiet(page);
  await seedManyTags(page, 60);
  const regions = {
    ...SPINE,
    ...GALLERY,
    "filter panel": { sel: ".kb-lib__panel" },
    "filter tags": { sel: ".kb-side .kb-side__row", all: true },
    "filter section heads": { sel: ".kb-side .kb-disclosure__head", all: true },
  };
  await probeSurface(page, test.info(), {
    surface: "many-tags",
    open: async (p) => {
      await goto("/?kb=canon", ".kb-lib__row")(p);
      await p.getByRole("button", { name: "Filter", exact: true }).click();
      const tags = p.locator(".kb-side .kb-disclosure__head", { hasText: "Tags" }).first();
      if ((await tags.getAttribute("aria-expanded")) !== "true") await tags.click();
    },
    settle: libraryReady(regions),
    regions,
    controlsRoot: CHROME,
  });
});

test("search", async ({ page }) => {
  await quiet(page);
  await probeSurface(page, test.info(), {
    surface: "search",
    open: goto("/search?q=canon&kb=canon", ".kb-search"),
    // The page's own regions start uncapped, like the Library's: the rows of before measured parts that are gone.
    regions: { ...SPINE, "search page": { sel: ".kb-search", must: true }, "search tools": { sel: ".kb-lib__tools" } },
    controlsRoot: CHROME,
  });
});

// ---------------------------------------------------------------- Reader

test("reader", async ({ page }) => {
  await quiet(page);
  await probeSurface(page, test.info(), { surface: "reader", open: goto(ARTIFACT, ".kb-ctxbar"), regions: { ...SPINE, ...READER }, controlsRoot: CHROME });
});

test("reader with the comments panel", async ({ page }) => {
  await quiet(page);
  await probeSurface(page, test.info(), {
    surface: "reader-comments",
    open: async (p) => {
      await goto(ARTIFACT, ".kb-ctxbar")(p);
      if (!(await p.locator(".comments-panel").isVisible().catch(() => false))) {
        await p.locator('[data-kb-act="dock-comments"]').first().click().catch(() => undefined);
      }
      await p.locator(".comments-panel").waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
      // The comments arrive after the panel: the row-action regions need at least one comment row.
      await p.locator(".cp__row-actions").first().waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
    },
    regions: { ...SPINE, ...READER, ...COMMENTS },
    controlsRoot: CHROME,
    after: async (p, size, rows) => {
      // POLISH-WEB: every comment's action line is ONE line (all of a row's buttons share a top edge and a
      // height within 1 px) and no taller than one control (CI measured 24 px at both sizes). The file-scope composer
      // is capped at the CI-measured 194.4 px (rounded up to 195). These caps live here, not in desk-caps.json:
      // a cap row needs a baseline row and the baseline is not edited by this unit.
      const line = rows.find((r) => r.region === "row actions");
      for (const b of line?.boxes ?? []) {
        expect(b.h, `row actions line height at ${sizeLabel(size)}`).toBeLessThanOrEqual(26);
      }
      const scope = rows.find((r) => r.region === "file-scope composer");
      if (scope?.box) expect(scope.box.h, `file-scope composer height at ${sizeLabel(size)}`).toBeLessThanOrEqual(195);
      const buttons = await p.locator(".cp__row-actions").first().locator("button").evaluateAll((els) =>
        els.map((e) => {
          const r = e.getBoundingClientRect();
          return { y: r.y, h: r.height };
        }),
      );
      for (const b of buttons) {
        expect(Math.abs(b.y - buttons[0].y), `row action button top at ${sizeLabel(size)}`).toBeLessThanOrEqual(1);
        expect(Math.abs(b.h - buttons[0].h), `row action button height at ${sizeLabel(size)}`).toBeLessThanOrEqual(1);
      }
    },
  });
});

test("reader two-pane", async ({ page }) => {
  await quiet(page);
  await probeSurface(page, test.info(), {
    surface: "reader-pane2",
    open: goto(`${ARTIFACT}?pane2=${encodeURIComponent("canon:cost-of-abstraction.html")}`, ".kb-ctxbar"),
    regions: { ...SPINE, ...READER, "pane frames": { sel: ".detail__frame", all: true } },
    controlsRoot: CHROME,
  });
});

// ---------------------------------------------------------------- Sessions, Slates, Settings, Notes (non-owned regression row)

test("sessions", async ({ page }) => {
  await quiet(page);
  await probeSurface(page, test.info(), {
    surface: "sessions",
    open: goto("/sessions", '[data-testid="worklog-view"]'),
    // What the page itself may take is held by spa-worklog.spec.ts, over days that do not change.
    regions: SPINE,
    controlsRoot: CHROME,
  });
});

test("slates", async ({ page }) => {
  await quiet(page);
  await probeSurface(page, test.info(), {
    surface: "slates",
    open: goto("/slates", ".slates-view"),
    regions: { ...SPINE, page: { sel: ".slates-view" }, "first content row": { sel: '[data-testid^="slate-row-"]' } },
    controlsRoot: CHROME,
  });
});

test("slate-board", async ({ page }) => {
  // DK-SESS-B: the board (the list is the `slates` case above). Skips, never fails, when the seed's slate routes refused.
  test.skip(!seed?.slate, "seed slate missing");
  await quiet(page);
  await probeSurface(page, test.info(), {
    surface: "slate-board",
    open: goto(`/slates/${seed!.slate!.slug}`, '[role="status"][aria-label="Now and warnings"]'),
    regions: {
      ...SPINE,
      "now band": { sel: ".slate-now" },
      "card footer": { sel: ".slate-card__acts", all: true },
      columns: { sel: ".slate-board__cols" },
    },
    controlsRoot: CHROME,
  });
});

test("settings", async ({ page }) => {
  await quiet(page);
  await probeSurface(page, test.info(), {
    surface: "settings",
    open: goto("/settings", '[role="tablist"]'),
    // The tablist box itself is not a row: its height moved by 44px between two CI runs of one commit (an async
    // element inside it), and a ratchet row that flickers is worse than none. The 14 tab boxes are stable.
    regions: { ...SPINE, tabs: { sel: '[role="tablist"] [role="tab"]', all: true } },
    controlsRoot: CHROME,
  });
});

test("notes (non-owned regression row)", async ({ page }) => {
  await quiet(page);
  await probeSurface(page, test.info(), {
    surface: "notes",
    open: goto("/notes", '[data-testid="notes-view"]'),
    regions: {
      ...SPINE,
      page: { sel: '[data-testid="notes-view"]', must: true },
      head: { sel: ".kb-notes__head" },
      search: { sel: ".kb-notes__search" },
    },
    controlsRoot: CHROME,
  });
});

// ---------------------------------------------------------------- the Spine worst cases

test("spine: four chips and a 44-character identity", async ({ page }) => {
  await seedAllChips(page);
  await seedLongIdentity(page);
  await probeSurface(page, test.info(), {
    surface: "spine-chips",
    open: async (p) => {
      // Not the Library: its bar has no central field, so it is not the crowded one.
      await goto("/notes", ".kb-head")(p);
      await expectAllChips(p);
      await expect(p.locator("[data-kb-identity]")).toHaveText(LONG_USER);
    },
    regions: { ...SPINE, ...CHIPS },
    controlsRoot: CHROME,
  });
});

test("spine: four chips, long identity and both banners (document must fit)", async ({ page, context }) => {
  await seedAllChips(page);
  const ident = await installIdentity(page, { user: LONG_USER });
  try {
    let shown = false;
    await probeSurface(page, test.info(), {
      surface: "spine-banners",
      open: async (p) => {
        if (shown) return; // the page and its banners persist across the two viewports
        await goto("/notes?sse=direct", ".kb-head")(p);
        await expectAllChips(p);
        await withBanners(p, context, ident);
        shown = true;
      },
      regions: { ...SPINE, ...CHIPS },
      doc: true,
      fit: true,
      controlsRoot: CHROME,
    });
  } finally {
    // A failed attempt must not leave the context offline or a handler in flight for the next test.
    await context.setOffline(false).catch(() => undefined);
    await ident.teardown();
    await page.unrouteAll({ behavior: "ignoreErrors" }).catch(() => undefined);
  }
});

// ---------------------------------------------------------------- Terminals

for (const n of [1, 8, 20]) {
  test(`terminals hub with ${n} row${n === 1 ? "" : "s"}`, async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await seedTerminals(page, n, TERM_ID);
    await probeSurface(page, test.info(), {
      surface: `terminals-${n}`,
      open: goto("/terminals", '[data-testid="hub-row"]'),
      regions: { ...SPINE, ...TERM_HUB },
      doc: true,
      controlsRoot: CHROME,
      after: async (p, size, rows) => {
        const ys = await p.evaluate(() => [...document.querySelectorAll('[data-testid="hub-row"]')].map((e) => Math.round(e.getBoundingClientRect().top * 10) / 10));
        const pitch = ys.slice(1).map((y, i) => Math.round((y - ys[i]) * 10) / 10);
        console.log(`${PREFIX} pitch terminals-${n} ${sizeLabel(size)} rows=${ys.length} pitch=${pitch.join("/") || "none"}`);
        // DKHUB: nothing the hub page draws reaches past the viewport.
        const past = await p.evaluate(() => {
          const hub = document.querySelector('[data-testid="hub-page"]');
          if (!hub) return ["no hub page"];
          return [hub, ...hub.querySelectorAll("*")]
            .filter((e) => e.getBoundingClientRect().right > window.innerWidth + 0.5)
            .map((e) => `${e.tagName.toLowerCase()}.${String(e.className).slice(0, 40)}`);
        });
        expect(past, `terminals-${n} ${sizeLabel(size)} hub elements past the viewport`).toEqual([]);
        // DK-HUB-2: the page is 72rem wide (below 1600; see TERMUI just below). The stored caps no longer hold the
        // header, filter row and rows to the old 752 / 598 px widths (they were removed with this change), so the
        // new widths are asserted here: a lower bound, the 72rem ceiling, no sideways scroll; the header and the
        // filter row keep their old height caps (they only ever go down).
        // TERMUI: the rows sit in one card per project (the seed gives every fourth terminal one shared project,
        // the rest a project each). From 1600 the page grows (its ceiling is 112rem; at 1920 the view gives it
        // 1536 px) and the PROJECT cards sit in two columns; inside a card the rows stay one per line at every
        // width. A row is three lines now, which is the one height that went up (below).
        const wide = size.width >= 1600;
        const at = (region: string) => rows.find((r) => r.size === sizeLabel(size) && r.region === region);
        const hdr = at("hub header")?.box;
        const filt = at("hub filter row")?.box;
        // Rows inside a folded Completed group have no box (0 wide); only the drawn ones are read. With this seed
        // every ended terminal is alone in its project, so its group is open and all n rows are drawn.
        const rowBoxes = (at("hub rows")?.boxes ?? []).filter((b) => b.w > 0);
        expect(rowBoxes.length, `terminals-${n} ${sizeLabel(size)} every row is drawn`).toBe(n);
        const projects = new Set(Array.from({ length: n }, (_, i) => (i % 4 === 3 ? "shared" : `p${i}`))).size;
        const groupBoxes = at("hub groups")?.boxes ?? [];
        expect(groupBoxes.length, `terminals-${n} ${sizeLabel(size)} one group per project`).toBe(projects);
        expect(at("hub group heads")?.boxes?.length, `terminals-${n} ${sizeLabel(size)} one header per group`).toBe(projects);
        expect(at("hub tally")?.box, `terminals-${n} ${sizeLabel(size)} tally`).toBeTruthy();
        expect(at("hub tools")?.box, `terminals-${n} ${sizeLabel(size)} tools row`).toBeTruthy();
        expect(hdr, `terminals-${n} ${sizeLabel(size)} hub header`).toBeTruthy();
        expect(hdr!.w, `terminals-${n} ${sizeLabel(size)} hub header width`).toBeLessThanOrEqual(wide ? 1792.5 : 1152.5);
        expect(hdr!.w, `terminals-${n} ${sizeLabel(size)} hub header width floor`).toBeGreaterThanOrEqual(wide ? 960 : 900);
        expect(hdr!.h, `terminals-${n} ${sizeLabel(size)} hub header height`).toBeLessThanOrEqual(36);
        expect(filt?.w ?? 0, `terminals-${n} ${sizeLabel(size)} filter row width`).toBeGreaterThanOrEqual(wide ? 960 : 900);
        expect(filt?.h ?? 0, `terminals-${n} ${sizeLabel(size)} filter row height`).toBeLessThanOrEqual(25.4);
        expect(rowBoxes.length, `terminals-${n} ${sizeLabel(size)} drawn rows`).toBeGreaterThan(0);
        // TERMUI: a row was two lines (57 px: 2 border + 16 padding + an 18.2 px name + 4 gap + a 16.8 px meta
        // line) and is three, with a 4 px gap twice: the name line (14 px at the page's 1.5 line height = 21 px,
        // taller than the 20 px harness chip beside it), the state line (the 20 px run badge), and the facts
        // line (12 px at 1.5 = 18 px): 2 + 16 + 21 + 4 + 20 + 4 + 18 = 85. MEASURED (85 at both sizes, every
        // row, every run state); each term is a px line height or a fixed box, so no font metric moves it.
        const ROW_H = 85;
        expect(Math.max(0, ...rowBoxes.map((b) => b.h)), `terminals-${n} ${sizeLabel(size)} row height (three single lines)`).toBeLessThanOrEqual(ROW_H);
        // Every row is the same card: no row grew a wrapped line the others do not have.
        expect(Math.max(...rowBoxes.map((b) => b.h)) - Math.min(...rowBoxes.map((b) => b.h)), `terminals-${n} ${sizeLabel(size)} row heights agree`).toBeLessThanOrEqual(0.5);
        // The cards are the columns: two from 1600 once there are two projects, one otherwise. The rows have
        // exactly the cards' left edges (one row per line inside a card, never two columns of rows in one card).
        const cardCols = new Set(groupBoxes.map((g) => Math.round(g.x)));
        expect(cardCols.size, `terminals-${n} ${sizeLabel(size)} card columns`).toBe(wide && projects > 1 ? 2 : 1);
        const cols = new Set(rowBoxes.map((b) => Math.round(b.x)));
        expect(cols.size, `terminals-${n} ${sizeLabel(size)} row columns`).toBe(cardCols.size);
        // Below 1600 a card keeps the page's width. From 1600 it is one of two columns: half the page less the
        // column gap (measured 760 of 1536 at 1920), also when it is the only card. The tally spans the page
        // like the filter row.
        for (const g of groupBoxes) {
          expect(g.w, `terminals-${n} ${sizeLabel(size)} group width`).toBeLessThanOrEqual((wide ? hdr!.w / 2 : hdr!.w) + 0.5);
          expect(g.w, `terminals-${n} ${sizeLabel(size)} group width floor`).toBeGreaterThanOrEqual(wide ? 720 : 900);
        }
        expect(at("hub tally")!.box!.w, `terminals-${n} ${sizeLabel(size)} tally width`).toBeLessThanOrEqual(hdr!.w + 0.5);
        // hub-row is the link inside the list item (the item holds the actions beside it): measured 759.3 px of a
        // 942 px item at 1280 and 543.3 px of a 726 px item at 1920.
        for (const b of rowBoxes) expect(b.w, `terminals-${n} ${sizeLabel(size)} row width`).toBeGreaterThanOrEqual(wide ? 480 : 560);
        const over = await p.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
        expect(over, `terminals-${n} ${sizeLabel(size)} horizontal overflow`).toBeLessThanOrEqual(0);
      },
    });
  });
}

test("terminal page", async ({ page }) => {
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await probeSurface(page, test.info(), {
    surface: "terminal-page",
    open: async (p) => {
      await p.goto(`${BASE}/terminals/${TERM_ID}`);
      await p.locator("[data-kb-term]").waitFor({ state: "visible", timeout: 30_000 }).catch(() => undefined);
      await expect(p.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    },
    regions: { ...SPINE, ...TERM_PAGE },
    doc: true,
    // The shell bar is gone on desktop (the rail toggle lives in the title bar). The title bar is the chrome root:
    // the shell's own rail column is still laid out past the 1280 edge by the Spine's width (DK-SHELL's to fix).
    controlsRoot: '[data-testid="kb-term-bar"]',
    // TERMUI: with no stored choice the side column is the 44 px rail (not the 288 px list) at BOTH sizes: there
    // is no closed 25 px handle state any more. At both sizes nothing overflows.
    after: async (p, size, rows) => {
      const sz = sizeLabel(size);
      const at = (region: string) => rows.find((r) => r.size === sz && r.region === region)?.box;
      // At 1920 the view was 1254 px wide beside the 288 px list; the 44 px rail only widens it (DK-HUB-2; measured
      // 1502). At 1280 the column grew from the 25 px handle to the 44 px rail and the shell's rail-mode gutters
      // gave the room back: the terminal box is 880 px wide where it was 879, the view inside it 862 (measured;
      // every term is a px track, no font metric). The xterm view has no cap row (caps are maxima), so its floor
      // is held here.
      expect(at("xterm view")?.w ?? 0, `terminal-page ${sz} xterm view width`).toBeGreaterThanOrEqual((size.width >= 1600 ? 1254 : 860) - 0.5);
      expect(await p.locator('[data-testid="hub-rail"]').count(), `terminal-page ${sz} rail present`).toBe(1);
      expect(await p.locator('[data-testid="hub-switcher"]').count(), `terminal-page ${sz} list absent`).toBe(0);
      expect(Math.abs((at("hub rail")?.w ?? 0) - 44), `terminal-page ${sz} rail width`).toBeLessThanOrEqual(1);
      expect(rows.find((r) => r.size === sz && r.region === "hub rail marks")?.boxes?.length, `terminal-page ${sz} one mark for the one terminal`).toBe(1);
      // The rail is its own track: the shell starts where it ends, and the view sits right of it.
      const side = at("hub rail");
      const view = at("xterm view");
      expect(side && view ? view.x - (side.x + side.w) : -1, `terminal-page ${sz} view right of the rail`).toBeGreaterThanOrEqual(0);
      // The right rail's strip: the tablist and the Shrink control share one line inside the rail.
      const strip = at("rail strip");
      const tabs = at("shell tabs");
      const shrink = at("rail shrink");
      expect(strip && tabs && shrink, `terminal-page ${sz} strip, tabs and shrink exist`).toBeTruthy();
      expect(tabs!.x + tabs!.w, `terminal-page ${sz} tabs end before Shrink`).toBeLessThanOrEqual(shrink!.x + 0.5);
      expect(shrink!.x + shrink!.w, `terminal-page ${sz} Shrink inside the strip`).toBeLessThanOrEqual(strip!.x + strip!.w + 0.5);
      const over = await p.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      expect(over, `terminal-page ${sz} horizontal overflow`).toBeLessThanOrEqual(0);
    },
  });
});

// ---------------------------------------------------------------- presence rows, stubs, caps

const run = (): Row[] => loadRun();
const MUST: [string, string[]][] = [
  ["home-grid", ["spine", "library head", "first card"]],
  ["reader", ["spine", "reader rail"]],
  ["reader-comments", ["spine", "reader rail"]],
  ["notes", ["spine", "page"]],
  ["terminal-page", ["spine", "xterm view"]],
];

test.describe("DK-TERM-A terminal page", () => {
  test("the shell bar and its head are gone at both sizes, and the title bar exists", () => {
    const rows = run();
    for (const size of SIZES) {
      expect(boxOf(rows, "terminal-page", size, "shell bar"), `shell bar ${sizeLabel(size)}`).toBeNull();
      expect(boxOf(rows, "terminal-page", size, "shell head"), `shell head ${sizeLabel(size)}`).toBeNull();
      expect(boxOf(rows, "terminal-page", size, "title bar"), `title bar ${sizeLabel(size)}`).not.toBeNull();
    }
  });

  // The xterm view only grows (its cap row is gone: caps are maxima): never shorter, never lower on the page than
  // the baseline (1280x720: top 127.6, 575.4 high; 1920x1080: top 127.6, 935.4 high).
  test("the chrome above the xterm view is no taller than the baseline and the view is no shorter", () => {
    const rows = run();
    const want: [number, number, number][] = [
      [0, 127.6, 575.4],
      [1, 127.6, 935.4],
    ];
    for (const [i, top, h] of want) {
      const b = boxOf(rows, "terminal-page", SIZES[i], "xterm view");
      expect(b, `xterm view ${sizeLabel(SIZES[i])}`).not.toBeNull();
      expect(b!.y, `xterm view top ${sizeLabel(SIZES[i])}`).toBeLessThanOrEqual(top);
      expect(b!.h, `xterm view height ${sizeLabel(SIZES[i])}`).toBeGreaterThanOrEqual(h);
    }
  });
});

test.describe("presence rows", () => {
  for (const [surface, regions] of MUST) {
    test(`${surface}: ${regions.join(", ")} exist at both sizes`, () => {
      const rows = run();
      for (const size of SIZES) {
        for (const region of regions) expect(boxOf(rows, surface, size, region), `${surface} ${sizeLabel(size)} ${region}`).not.toBeNull();
      }
    });
  }
  test("the seeded chips render: count of visible Spine chips == seeded count", async () => {
    const rows = run();
    for (const size of SIZES) {
      const r = rows.find((x) => x.surface === "spine-chips" && x.size === sizeLabel(size) && x.region === "spine chips");
      expect(r?.boxes?.length, `spine-chips ${sizeLabel(size)} chip boxes`).toBe(CHIP_SELECTORS.length);
    }
  });
  test("the seeded chips and both banners render together", async () => {
    const rows = run();
    for (const size of SIZES) {
      const r = rows.find((x) => x.surface === "spine-banners" && x.size === sizeLabel(size) && x.region === "spine chips");
      expect(r?.boxes?.length, `spine-banners ${sizeLabel(size)} chip boxes`).toBe(CHIP_SELECTORS.length);
      expect(boxOf(rows, "spine-banners", size, "daemon banner"), `daemon banner ${sizeLabel(size)}`).not.toBeNull();
      expect(boxOf(rows, "spine-banners", size, "new-build banner"), `new-build banner ${sizeLabel(size)}`).not.toBeNull();
    }
  });
  test("the 20-terminal hub lists 20 rows", () => {
    const r = run().find((x) => x.surface === "terminals-20" && x.size === sizeLabel(SIZES[0]) && x.region === "hub rows");
    expect(r?.boxes?.length).toBe(20);
  });
});

test("fixtures seed something: visibleChips on a seeded page is the seeded count", async ({ page }) => {
  await seedAllChips(page);
  await page.goto(`${BASE}/?kb=canon`);
  await expectAllChips(page);
  expect(await visibleChips(page)).toBe(CHIP_SELECTORS.length);
});

test("desk stylesheets reach :root at 1280 and are absent at 390", async ({ page }) => {
  const NAMES = ["shell", "shell-overlays", "library", "reader", "comments", "sessions", "slates", "terminal", "hub"];
  const read = () =>
    page.evaluate((ns) => ns.map((n) => [n, getComputedStyle(document.documentElement).getPropertyValue(`--desk-${n}`).trim()] as const), NAMES);
  await quiet(page);
  await goto("/?kb=canon", ".kb-head")(page);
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

test("non-owned regression row (Notes) equals the baseline", () => {
  const baseline = rowsOf(readRowSet(BASELINE_PATH), "notes");
  expect(baseline.length).toBeGreaterThan(0);
  const got = new Map(run().filter((r) => r.surface === "notes").map((r) => [`${r.size} | ${r.region}`, r]));
  // The Spine regions belong to DK-SHELL-A (a wider launcher and a smaller right cluster are the point);
  // they are held by the explicit bounds in "every row is at or under its cap" instead.
  for (const b of baseline.filter((r) => !r.region.startsWith("spine"))) {
    const g = got.get(`${b.size} | ${b.region}`);
    expect(g, `notes ${b.size} ${b.region} present`).toBeTruthy();
    expect(g!.box === null, `notes ${b.size} ${b.region} null-ness`).toBe(b.box === null);
    if (b.box && g!.box) {
      expect(Math.abs(g!.box.w - b.box.w), `${b.region} w`).toBeLessThanOrEqual(0.5);
      expect(Math.abs(g!.box.h - b.box.h), `${b.region} h`).toBeLessThanOrEqual(0.5);
    }
  }
});

test("the Spine search launcher is no narrower than the baseline (DKSHELLA)", () => {
  // Caps are upper bounds, so a launcher that shrank would pass them; this is the floor.
  const baseline = readRowSet(BASELINE_PATH);
  let compared = 0;
  // The Library has a field on the page and no launcher; the pages beside it do.
  for (const surface of ["notes", "reader", "spine-chips"]) {
    for (const b of rowsOf(baseline, surface).filter((r) => r.region === "spine search" && r.box)) {
      const g = run().find((r) => r.surface === surface && r.size === b.size && r.region === "spine search");
      expect(g?.box, `${surface} ${b.size} spine search present`).toBeTruthy();
      expect(g!.box!.w, `${surface} ${b.size} search launcher width (baseline ${b.box!.w})`).toBeGreaterThanOrEqual(b.box!.w - 0.5);
      compared += 1;
    }
  }
  expect(compared).toBe(6);
});

test("every row is at or under its cap", () => {
  // DKSHELLA: three families of rows are measured against an EXPLICIT width bound instead of the baseline
  // width (their height still rides the stored caps): the search launcher grows into the room the lighter
  // right cluster frees (its floor is its own test above; upper bound = the widest launcher any baseline
  // surface measured, 560px); and on the two chip surfaces at 1280 the baseline measured the doors and the
  // switcher AFTER the old `:has(.kb-waiting--blocked)` squeeze, so they are held to the widths the quiet
  // surfaces already cap (switcher 517px, each door 87px).
  const rows = run();
  const BOUND_W = (r: Row): number | null => {
    if (r.region === "spine search") return 560;
    // The document's title takes the room that the bar has left, so its parts are held to the bar itself. What the
    // buttons take is still capped on its own ("context bar buttons").
    if (r.region === "context bar children") return rows.find((x) => x.surface === r.surface && x.size === r.size && x.region === "context bar")?.box?.w ?? null;
    // These pages are about no corpus: the pill says "Corpora", two letters more than the measured "canon".
    if (r.region === "spine switcher" && /^(sessions|slates|slate-board)$/.test(r.surface)) return 531;
    if (/^spine-(chips|banners)$/.test(r.surface) && r.size === "1280x720") {
      if (r.region === "spine switcher") return 517;
      if (r.region === "spine doors") return 87;
    }
    return null;
  };
  const caps = readRowSet(CAPS_PATH);
  const lifted: RowSet = {
    ...caps,
    rows: caps.rows.map((r) => {
      const w = BOUND_W(r);
      if (w === null) return r;
      return { ...r, box: r.box && { ...r.box, w }, boxes: r.boxes?.map((b) => ({ ...b, w })) };
    }),
  };
  expect(assertCaps(rows, lifted)).toEqual([]);
});

test("desktop probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
