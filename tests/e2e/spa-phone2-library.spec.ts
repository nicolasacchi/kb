import { test, expect, type Page } from "./test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { BASE, installCloseWatcherStub } from "./helpers";
import { SETTLE, boxesOf } from "./fixtures/boxes";
import { SIZES, boxOf, keyboard, noHorizontalOverflow, probeSurface, type Region, type Row, type Size } from "./fixtures/phone2-probe";

// PH2LIB (PHUI2 LIB) - the Library and Search on a phone. At 390x760 with touch: the Library bar is one 44 px
// row (scope + count, a Sort trigger that names the current sort, a View trigger); the folder verbs live in the
// View sheet; the gutter is 12 px; cards are compact (--kb-card-h) and Index rows no longer overlap; the Search
// top bar is [filters][input][saved] with the filters body in a shared Sheet. At 1280 the desktop DOM is the
// same as before (the desktop-DOM hashes are the byte proof; the assertions here are the readable twin).
// The last describe turns every `owner: "LIB"` row of phone2-caps.json into an assertion (RB1: the caps file
// is the one place the numbers live; `enforced` is what CI holds today).

const TOUCH = { hasTouch: true, isMobile: true } as const;
const grid = (page: Page) => page.locator(".virtual-grid .kb-card").first();

test.describe("library (390x760)", () => {
  test.use({ viewport: { width: 390, height: 760 }, ...TOUCH });

  test("the bar is ONE 44 px row: title + count, a Sort trigger with its caption, a View trigger", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&sort=title`);
    const bar = page.locator("[data-kb-viewbar]").first();
    await expect(bar).toBeVisible();
    const sort = page.locator('[data-kb-viewbar-trigger="sort"]');
    const view = page.locator('[data-kb-viewbar-trigger="view"]');
    await expect(sort).toBeVisible();
    await expect(view).toBeVisible();
    await expect(async () => {
      const parts = { bar: "[data-kb-viewbar]", sort: '[data-kb-viewbar-trigger="sort"]', view: '[data-kb-viewbar-trigger="view"]' };
      const box = await boxesOf(page, parts, { first: true });
      expect(box.bar.height).toBeLessThanOrEqual(44.5);
      expect(box.bar.height).toBeGreaterThanOrEqual(43.5);
      for (const b of [box.sort, box.view]) {
        expect(b.height).toBeGreaterThanOrEqual(43.5);
        expect(b.width).toBeGreaterThanOrEqual(43.5);
        expect(b.y).toBeGreaterThanOrEqual(box.bar.y - 0.5);
        expect(b.y + b.height).toBeLessThanOrEqual(box.bar.y + box.bar.height + 0.5);
      }
    }).toPass(SETTLE);
    // the current sort rides the trigger as generated content, never a second node
    expect(await sort.evaluate((el) => getComputedStyle(el, "::after").content)).toBe('"title"');
    // no ms in the count, and no second row
    await expect(page.locator(".kb-viewbar__count")).not.toContainText("ms");
    const tops = await bar.evaluate((b) =>
      [...b.querySelectorAll<HTMLElement>(".kb-viewbar__lead, .kb-viewbar__clusters")].map((c) => Math.round(c.getBoundingClientRect().top)),
    );
    expect(new Set(tops).size).toBe(1);
  });

  test("Sort opens a sheet holding the sort select and the direction; both write the URL", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await page.locator('[data-kb-viewbar-trigger="sort"]').click();
    const sheet = page.getByRole("dialog", { name: "Sort" });
    await expect(sheet).toBeVisible();
    await sheet.locator('[data-kb-viewbar-control="sort"]').selectOption("words");
    await expect(page).toHaveURL(/sort=words/);
    await sheet.locator('[data-kb-viewbar-control="sort-dir"]').click();
    await expect(page).toHaveURL(/dir=asc/);
    await expect(sheet).toHaveCount(0);
  });

  test("View holds View, Group and Density with their data-kb-viewbar-control ids", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await page.locator('[data-kb-viewbar-trigger="view"]').click();
    const sheet = page.getByRole("dialog", { name: "View" });
    await expect(sheet).toBeVisible();
    for (const id of ["view", "group", "density"]) await expect(sheet.locator(`[data-kb-viewbar-control="${id}"]`)).toHaveCount(1);
    await sheet.locator('[data-kb-viewbar-control="view"]').selectOption("list");
    await expect(page).toHaveURL(/view=list/);
  });

  test("inside a folder the verbs live in the View sheet with their data-kb-act hooks", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&folder=pm`);
    await expect(page.locator(".gallery__controls")).toHaveCount(0);
    await page.locator('[data-kb-viewbar-trigger="view"]').click();
    const sheet = page.getByRole("dialog", { name: "View" });
    const exact = sheet.locator('[data-kb-act="folder-exact"]');
    await expect(exact).toBeVisible();
    await expect(exact).toHaveAttribute("aria-pressed", "false");
    await expect(sheet.locator('[data-kb-act="rename-folder"]')).toBeVisible();
    await expect(sheet.locator('[data-kb-act="folder-zip"]')).toBeVisible();
    await expect(sheet.locator('[data-kb-act="folder-ebook"]')).toBeVisible();
    await exact.click();
    await expect(page).toHaveURL(/folder_exact=1/);
    // the sheet closed on the action; the rename modal opens from the same hook
    await page.locator('[data-kb-viewbar-trigger="view"]').click();
    await page.getByRole("dialog", { name: "View" }).locator('[data-kb-act="rename-folder"]').click();
    await expect(page.locator("dialog.kb-move")).toBeVisible();
  });

  test("the gutter is 12 px: content at least 358 wide, nothing scrolls sideways", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await expect(grid(page)).toBeVisible();
    const w = await page.locator(".gallery").evaluate((el) => {
      const cs = getComputedStyle(el);
      return el.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
    });
    expect(w).toBeGreaterThanOrEqual(358);
    expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
  });

  test("the first card is --kb-card-h tall, a compact 132, and the stride follows it", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    const card = grid(page);
    await expect(card).toBeVisible();
    const css = await page.locator(".virtual-grid").evaluate((el) => getComputedStyle(el).getPropertyValue("--kb-card-h").trim());
    expect(css).toBe("132px");
    const h = (await card.boundingBox())!.height;
    expect(Math.round(h)).toBe(132);
    // consecutive rows sit one card + 14 px apart (the virtualizer's stride is the same constant)
    const tops = await page.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>(".virtual-grid [data-row]")].slice(0, 3).map((r) => r.getBoundingClientRect().top),
    );
    if (tops.length >= 2) expect(Math.round(tops[1] - tops[0])).toBe(146);
  });

  test("Index rows do not overlap (Q3: the stride is measured, not 32 px)", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&view=list`);
    const rows = page.locator(".list-row:not(.list-row--head)");
    await expect(rows.first()).toBeVisible();
    const gaps = await rows.evaluateAll((els) => {
      const r = els.slice(0, 12).map((e) => e.getBoundingClientRect());
      return r.slice(1).map((b, i) => b.top - r[i].bottom);
    });
    expect(gaps.length).toBeGreaterThan(1);
    for (const g of gaps) expect(g).toBeGreaterThanOrEqual(-0.5);
  });

  test("every control in the bar is a 44 px target", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&tags=pm`);
    await expect(page.locator("[data-kb-viewbar]").first()).toBeVisible();
    for (const el of await page.locator("[data-kb-viewbar] button, [data-kb-viewbar] select").all()) {
      if (!(await el.isVisible())) continue;
      const b = (await el.boundingBox())!;
      expect(b.height).toBeGreaterThanOrEqual(43.5);
    }
  });
});

test.describe("library chips and paging (390x760)", () => {
  test.use({ viewport: { width: 390, height: 760 }, ...TOUCH });

  test("filter chips are ONE scrollable row of 32 px chips, each remove button a 44 px hit", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&tags=pm,kitchen`);
    const row = page.locator(".kb-gallery-viewbar__filters");
    await expect(row).toBeVisible();
    const css = await row.evaluate((el) => {
      const cs = getComputedStyle(el);
      return { wrap: cs.flexWrap, ox: cs.overflowX };
    });
    expect(css.wrap).toBe("nowrap");
    expect(css.ox).toBe("auto");
    const chips = page.locator(".kb-fchip");
    expect(await chips.count()).toBeGreaterThanOrEqual(1);
    const tops = await chips.evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().top)));
    expect(new Set(tops).size).toBe(1);
    const chip = chips.first();
    expect(Math.round((await chip.boundingBox())!.height)).toBe(32);
    // the remove button is 24 px drawn, 44 px to the hand (its ::after reaches 10 px past each edge)
    const x = chip.locator(".kb-fchip__x");
    const box = (await x.boundingBox())!;
    expect(Math.round(box.height)).toBe(24);
    const hit = await x.evaluate((el) => {
      const a = getComputedStyle(el, "::after");
      return { inset: a.top, pos: a.position };
    });
    expect(hit.pos).toBe("absolute");
    expect(hit.inset).toBe("-10px");
    // a tap 5 px outside the drawn button still lands on it
    const hitEl = await page.evaluate(
      ([cx, cy]) => document.elementFromPoint(cx, cy)?.closest(".kb-fchip__x") !== null,
      [box.x + box.width + 5, box.y + box.height / 2] as [number, number],
    );
    expect(hitEl).toBe(true);
  });

  test("grouped Library 'load more' is full width and 44 px tall when the server has another page", async ({ page }) => {
    await page.route(/\/api\/kb\/canon\/docs\?/, async (route) => {
      const res = await route.fetch();
      const json = await res.json();
      await route.fulfill({ response: res, json: { ...json, has_more: true } });
    });
    await page.goto(`${BASE}/?kb=canon&group=folder`);
    const more = page.locator(".gallery-load-more").first();
    await expect(more).toBeVisible();
    const b = (await more.boundingBox())!;
    const parent = (await more.evaluate((el) => el.parentElement!.getBoundingClientRect().width)) as number;
    expect(b.height).toBeGreaterThanOrEqual(43.5);
    expect(Math.round(b.width)).toBe(Math.round(parent));
  });
});

test.describe("search (390x760)", () => {
  test.use({ viewport: { width: 390, height: 760 }, ...TOUCH });

  test("the top bar is [filters][input][saved], each 44 px, with a 16 px input", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code`);
    const filters = page.locator(".kb-search__filters-btn");
    const input = page.locator(".kb-search__input");
    const saved = page.locator(".kb-search-saved__btn");
    await expect(filters).toBeVisible();
    const [f, i, s] = [await filters.boundingBox(), await input.boundingBox(), await saved.boundingBox()] as [Box0, Box0, Box0];
    // the input sits inside a 44 px box (a 1 px border each side leaves the field itself 42 px)
    const box = (await page.locator(".kb-search__box").boundingBox())!;
    for (const b of [f, s, box]) expect(b.height).toBeGreaterThanOrEqual(43.5);
    expect(f.width).toBeGreaterThanOrEqual(43.5);
    expect(s.width).toBeGreaterThanOrEqual(43.5);
    expect(i.width).toBeGreaterThanOrEqual(200);
    // left to right
    expect(f.x).toBeLessThan(i.x);
    expect(i.x).toBeLessThan(s.x);
    expect(await input.evaluate((el) => getComputedStyle(el).fontSize)).toBe("16px");
    expect(await input.getAttribute("enterkeyhint")).toBe("search");
    await expect(filters).toHaveAttribute("aria-label", "open filters");
    // one chip (caps=code) -> a count badge on the filter icon
    await expect(page.locator(".kb-search__filters-badge")).toHaveText("1");
  });

  test("the active-filter chip row is one nowrap scroller; 'clear all' is a 44 px X icon", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code&tags=pm`);
    const row = page.locator(".kb-search-chips");
    await expect(row).toBeVisible();
    const css = await row.evaluate((el) => {
      const cs = getComputedStyle(el);
      return { wrap: cs.flexWrap, ox: cs.overflowX };
    });
    expect(css.wrap).toBe("nowrap");
    expect(css.ox).toBe("auto");
    const chips = page.locator(".kb-search-chips__chip");
    expect(await chips.count()).toBeGreaterThanOrEqual(2);
    const tops = await chips.evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().top)));
    expect(new Set(tops).size).toBe(1);
    expect(Math.round((await chips.first().boundingBox())!.height)).toBe(32);
    const x = chips.first().locator(".kb-search-chips__x");
    expect(await x.evaluate((el) => getComputedStyle(el, "::after").top)).toBe("-10px");
    const clear = page.getByRole("button", { name: "clear all" });
    await expect(clear).toBeVisible();
    expect(await clear.innerText()).toBe("");
    await expect(clear.locator("svg")).toHaveCount(1);
    const cb = (await clear.boundingBox())!;
    expect(cb.width).toBeGreaterThanOrEqual(43.5);
    expect(cb.height).toBeGreaterThanOrEqual(43.5);
  });

  test("'show more' is full width and 44 px tall when a full page of hits came back", async ({ page }) => {
    await page.route(/\/api\/search\?/, async (route) => {
      const res = await route.fetch();
      const json = await res.json();
      const first = json.hits?.[0];
      if (!first) throw new Error("the canon search returned no hit to replicate");
      const hits = Array.from({ length: 20 }, (_, i) => ({ ...first, id: `${first.id}-${i}`, chunk_id: `${first.chunk_id ?? first.id}-${i}` }));
      return route.fulfill({ response: res, json: { ...json, hits } });
    });
    await page.goto(`${BASE}/search?kb=canon&caps=code&limit=20`);
    const more = page.locator(".kb-search__more");
    await more.scrollIntoViewIfNeeded();
    await expect(more).toBeVisible();
    const b = (await more.boundingBox())!;
    const parent = (await more.evaluate((el) => el.parentElement!.getBoundingClientRect().width)) as number;
    expect(b.height).toBeGreaterThanOrEqual(43.5);
    expect(Math.round(b.width)).toBe(Math.round(parent));
  });

  test("the sort direction toggle is ONE 44 px icon button in the More sheet (no second glyph button)", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code&sort=words`);
    await page.locator("[data-kb-viewbar] [data-kb-viewbar-more]").click();
    const sheet = page.getByRole("dialog", { name: "More" });
    await expect(sheet.locator('[data-kb-viewbar-control="sort-dir"]')).toHaveCount(1);
    await expect(sheet.locator(".sort-control__dir")).toHaveCount(0);
    const b = (await sheet.locator('[data-kb-viewbar-control="sort-dir"]').boundingBox())!;
    expect(b.height).toBeGreaterThanOrEqual(43.5);
  });

  test("a close request closes the filters sheet exactly once (one watcher made, none left)", async ({ page }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}/search?kb=canon&folder=pm`);
    const cw = () => page.evaluate(() => {
      const c = (window as unknown as { __cw: { made: number; live: number } }).__cw;
      return { made: c.made, live: c.live };
    });
    await page.locator(".kb-search__filters-btn").click();
    await expect(page.getByRole("dialog", { name: "search filters" })).toBeVisible();
    expect(await cw()).toEqual({ made: 1, live: 1 });
    await page.evaluate(() =>
      (window as unknown as { __cw: { instances: { alive: boolean; requestClose(): void }[] } }).__cw.instances
        .filter((w) => w.alive)
        .at(-1)!
        .requestClose(),
    );
    await expect(page.getByRole("dialog", { name: "search filters" })).toHaveCount(0);
    expect(await cw()).toEqual({ made: 1, live: 0 });
  });

  test("the filters button opens a Sheet named 'search filters'; Escape closes it once", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&folder=pm`);
    await page.locator(".kb-search__filters-btn").click();
    const dlg = page.getByRole("dialog", { name: "search filters" });
    await expect(dlg).toBeVisible();
    await expect(dlg.locator(".kb-sheet__body")).toBeVisible();
    // the folder tree inside draws icon chevrons and 44 px rows
    const row = dlg.locator(".rail-folder").first();
    await expect(row).toBeVisible();
    expect((await row.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    const chev = dlg.locator(".rail-folder-chev:not(.rail-folder-chev--leaf)");
    if ((await chev.count()) > 0) {
      expect(await chev.first().innerText()).toBe("");
      expect(await chev.first().locator("svg").count()).toBe(1);
    }
    await page.keyboard.press("Escape");
    await expect(dlg).toHaveCount(0);
  });

  test("Saved is a sheet and the two sheets are mutually exclusive", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code`);
    await page.locator(".kb-search-saved__btn").click();
    const saved = page.getByRole("dialog", { name: "saved and recent searches" });
    await expect(saved).toBeVisible();
    await expect(page.getByRole("dialog", { name: "search filters" })).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(saved).toHaveCount(0);
    await page.locator(".kb-search__filters-btn").click();
    await expect(page.getByRole("dialog", { name: "search filters" })).toBeVisible();
    await expect(page.getByRole("dialog")).toHaveCount(1);
  });

  test("opening one sheet while the other is OPEN swaps them (driven by DOM click, past the scrim)", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code`);
    await page.locator(".kb-search__filters-btn").click();
    await expect(page.getByRole("dialog", { name: "search filters" })).toBeVisible();
    await page.locator(".kb-search-saved__btn").evaluate((el) => (el as HTMLElement).click());
    await expect(page.getByRole("dialog", { name: "saved and recent searches" })).toBeVisible();
    await expect(page.getByRole("dialog", { name: "search filters" })).toHaveCount(0);
    await expect(page.getByRole("dialog")).toHaveCount(1);
    await page.locator(".kb-search__filters-btn").evaluate((el) => (el as HTMLElement).click());
    await expect(page.getByRole("dialog", { name: "search filters" })).toBeVisible();
    await expect(page.getByRole("dialog", { name: "saved and recent searches" })).toHaveCount(0);
    await expect(page.getByRole("dialog")).toHaveCount(1);
  });

  test("autofocus only without a query", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&q=kitchen`);
    await expect(page.locator(".kb-search__input")).toBeVisible();
    expect(await page.evaluate(() => document.activeElement?.getAttribute("aria-label"))).not.toBe("search query");
    await page.goto(`${BASE}/search?kb=canon`);
    await expect.poll(() => page.evaluate(() => document.activeElement?.getAttribute("aria-label"))).toBe("search query");
  });

  test("the ViewBar is one row: the count at its left, Mode, then More", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code`);
    const bar = page.locator("[data-kb-viewbar]").first();
    await expect(bar).toBeVisible();
    expect((await bar.boundingBox())!.height).toBeLessThanOrEqual(44.5);
    await expect(bar.locator(".kb-search__meta")).toBeVisible();
    await expect(page.locator(".kb-search__meta")).toHaveCount(1);
    await expect(bar.locator("[data-kb-viewbar-cluster]")).toHaveCount(1);
    await bar.locator("[data-kb-viewbar-more]").click();
    const sheet = page.getByRole("dialog", { name: "More" });
    for (const id of ["scope", "limit", "sort"]) await expect(sheet.locator(`[data-kb-viewbar-control="${id}"]`)).toHaveCount(1);
  });

  test("with the soft keyboard up (vvh 480) the input and the first result are inside the visual viewport", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code`);
    await page.locator(".kb-search-card").first().waitFor({ state: "visible", timeout: 20_000 });
    await page.locator(".kb-search__input").focus();
    await keyboard(page, 390, 760, 480);
    const input = (await page.locator(".kb-search__input").boundingBox())!;
    const first = (await page.locator(".kb-search-card").first().boundingBox())!;
    expect(input.y + input.height).toBeLessThanOrEqual(480);
    expect(first.y).toBeLessThan(480);
  });
});

test.describe("desktop (1280x800) is what it was", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("Library: no triggers, the folder verbs are in the ViewBar (DK-LIB-A), 196 px cards, 32 px gutter", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&folder=pm`);
    await expect(grid(page)).toBeVisible();
    expect(Math.round((await grid(page).boundingBox())!.height)).toBe(196);
    await expect(page.locator("[data-kb-viewbar-trigger]")).toHaveCount(0);
    await expect(page.locator('[data-kb-viewbar] [data-kb-act="folder-exact"]')).toBeVisible();
    await page.locator("[data-kb-viewbar-more]").click();
    await expect(page.locator('[data-kb-act="rename-folder"]')).toBeVisible();
    expect(await page.locator(".gallery").evaluate((el) => getComputedStyle(el).paddingLeft)).toBe("32px");
    expect(await page.locator(".virtual-grid").evaluate((el) => el.style.getPropertyValue("--kb-card-h"))).toBe("");
  });

  test("Search: the rail is inline, no filters button, text 'Saved · Recent'", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code`);
    await expect(page.locator(".kb-search-rail")).toBeVisible();
    await expect(page.locator(".kb-search__filters-btn")).toHaveCount(0);
    await expect(page.locator(".kb-search-saved__btn")).toContainText("Saved · Recent");
    await expect(page.locator("[data-kb-viewbar-more]")).toHaveCount(0);
    await expect(page.locator(".kb-search__meta")).toHaveCount(1);
  });
});

// ---- caps -------------------------------------------------------------------------------------------------

type Dim = { h?: number; w?: number; y?: number };
type CapRow = { surface: string; size: string; keyboard: string; region: string; owner: string; kind: string; cap: Dim | null; enforced: Dim | null };
type Derived = { id: string; size: string; owner: string; cap: Dim; enforced: Dim };
type Box0 = { x: number; y: number; width: number; height: number };

const CAPS = JSON.parse(readFileSync(join(__dirname, "fixtures", "phone2-caps.json"), "utf8")) as { rows: CapRow[]; derived: Derived[] };
const mine = CAPS.rows.filter((r) => r.owner === "LIB");
const asSize = (s: string): Size => {
  const [width, height] = s.split("x").map(Number);
  return { width, height };
};

const LIBRARY: Record<string, Region> = {
  spine: { sel: ".kb-head" },
  "view bar": { sel: "[data-kb-viewbar]" },
  "view bar controls": { sel: "[data-kb-viewbar] button, [data-kb-viewbar] select", all: true },
  "gallery body": { sel: ".gallery" },
  "front page": { sel: '[data-testid="frontpage"]' },
  "first card": { sel: ".kb-card" },
  cards: { sel: ".kb-card", all: true },
  "tab bar": { sel: ".kb-tabbar" },
  "index rows": { sel: ".list-row:not(.list-row--head)", all: true },
  "index head": { sel: ".list-row--head" },
};
const SEARCH: Record<string, Region> = {
  spine: { sel: ".kb-head" },
  "search page": { sel: ".kb-search" },
  "search top bar": { sel: ".kb-search__topbar" },
  "search input": { sel: ".kb-search input, .kb-head input" },
  "filters button": { sel: ".kb-search__filters-btn" },
  "view bar": { sel: "[data-kb-viewbar]" },
  "view bar clusters": { sel: "[data-kb-viewbar] .kb-viewbar__lead, [data-kb-viewbar] .kb-viewbar__clusters", all: true },
  "meta line": { sel: ".kb-search__meta" },
  "first result": { sel: ".kb-search-card" },
  "tab bar": { sel: ".kb-tabbar" },
};

const SURFACES: { surface: string; qs: string; ready: string; regions: Record<string, Region>; keyboard?: boolean; path?: string }[] = [
  { surface: "library-grid", qs: "", ready: ".kb-card", regions: LIBRARY },
  { surface: "library-list", qs: "&view=list", ready: ".list-row:not(.list-row--head)", regions: LIBRARY },
  { surface: "library-press", qs: "&view=press", ready: ".kb-head", regions: LIBRARY },
  { surface: "library-projects", qs: "&view=projects", ready: ".kb-head", regions: LIBRARY },
  { surface: "search", qs: "&caps=code", ready: ".kb-search-card", regions: SEARCH, keyboard: true, path: "/search" },
];

// Regions that MUST be measurable on a surface: a selector that stops matching (a rename, a removed node) would
// otherwise skip its cap rows silently. Regions legitimately absent on a surface (cards in the Index view, rows in
// the grid) are not listed.
const MUST_EXIST: Record<string, string[]> = {
  "library-grid": ["view bar", "view bar controls", "gallery body", "first card", "cards"],
  "library-list": ["view bar", "view bar controls", "gallery body", "index rows", "index head"],
  "library-press": ["view bar", "view bar controls", "gallery body"],
  "library-projects": ["view bar", "view bar controls", "gallery body"],
  search: ["search top bar", "search input", "filters button", "view bar", "first result"],
};

function judge(rows: Row[]): string[] {
  const bad: string[] = [];
  const surface = rows[0]?.surface ?? "";
  for (const region of MUST_EXIST[surface] ?? []) {
    for (const size of SIZES) {
      if (!boxOf(rows, surface, size, region)) bad.push(`${surface} ${size.width}x${size.height} ${region}: no measured box (selector matched nothing)`);
    }
  }
  for (const c of mine) {
    if (!c.cap || !c.enforced) continue;
    const box = boxOf(rows, c.surface, asSize(c.size), c.region, c.keyboard);
    const at = `${c.surface} ${c.size} ${c.keyboard} ${c.region} [${c.kind}]`;
    if (!box) continue;
    const lim = c.enforced;
    if (c.kind === "floor") {
      if (lim.w !== undefined && box.w < lim.w) bad.push(`${at}: w ${box.w} < floor ${lim.w}`);
      if (lim.h !== undefined && box.h < lim.h) bad.push(`${at}: h ${box.h} < floor ${lim.h}`);
    } else {
      if (lim.h !== undefined && box.h > lim.h) bad.push(`${at}: h ${box.h} > ${lim.h} (cap ${c.cap.h ?? "-"})`);
      if (lim.w !== undefined && box.w > lim.w) bad.push(`${at}: w ${box.w} > ${lim.w} (cap ${c.cap.w ?? "-"})`);
    }
  }
  return bad;
}

test.describe("PH2LIB caps (phone2-caps.json, owner LIB)", () => {
  test.use({ ...TOUCH, viewport: SIZES[0] });
  test.setTimeout(240_000);

  for (const s of SURFACES) {
    test(`caps: ${s.surface}`, async ({ page }, info) => {
      const rows = await probeSurface(page, info, {
        surface: s.surface,
        open: async (p) => {
          await p.goto(`${BASE}${s.path ?? "/"}?kb=canon${s.qs}`);
          await p.locator(s.ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
        },
        regions: s.regions,
        ...(s.keyboard
          ? {
              keyboard: true,
              beforeKeyboard: async (p: Page) => {
                await p.locator(".kb-search input, .kb-head input").first().focus().catch(() => undefined);
              },
            }
          : {}),
      });
      for (const line of judge(rows.filter((r) => r.surface === s.surface))) expect.soft(false, line).toBe(true);
      if (s.surface === "search") {
        for (const d of CAPS.derived.filter((x) => x.owner === "LIB" && x.id === "search-first-result-top")) {
          const box = boxOf(rows, "search", asSize(d.size), "first result");
          if (box && d.enforced.y !== undefined) expect.soft(box.y, `first result top at ${d.size} (cap ${d.cap.y})`).toBeLessThanOrEqual(d.enforced.y);
        }
      }
    });
  }
});
