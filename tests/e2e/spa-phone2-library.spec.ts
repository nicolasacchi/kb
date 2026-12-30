import { test, expect, type Page } from "./test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { BASE, installCloseWatcherStub } from "./helpers";
import { SETTLE, boxesOf } from "./fixtures/boxes";
import { SIZES, boxOf, keyboard, noHorizontalOverflow, probeSurface, type Region, type Row, type Size } from "./fixtures/phone2-probe";

// PH2LIB (PHUI2 LIB) - the Library and Search on a phone. At 390x760 with touch: the Library has a title with a Filter
// and a "More" icon beside it, one field, the documents, and Add floating over the tab bar; views, order and the
// verbs of a folder are in the More sheet. The gutter is 12 px; cards are compact (--kb-card-h) and Table rows do not
// overlap; the Search top bar is [filters][input][saved] with the filters body in a shared Sheet.
// The last describe turns every `owner: "LIB"` row of phone2-caps.json into an assertion (RB1: the caps file
// is the one place the numbers live; `enforced` is what CI holds today).

const TOUCH = { hasTouch: true, isMobile: true } as const;
const grid = (page: Page) => page.locator(".virtual-grid .kb-card").first();

test.describe("library (390x760)", () => {
  test.use({ viewport: { width: 390, height: 760 }, ...TOUCH });

  test("title, field, documents; Filter, More and Add are 44 px targets and nothing else is in the way", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await expect(page.getByTestId("library-groups")).toBeVisible();
    const add = page.locator(".kb-lib__add");
    await expect(add).toHaveCount(1);
    const more = page.locator(".kb-lib__head").getByRole("button", { name: "More", exact: true });
    for (const el of [page.getByRole("button", { name: "Filter", exact: true }), more, add, page.getByRole("searchbox", { name: "Search documents" })]) {
      const b = (await el.boundingBox())!;
      expect(b.height).toBeGreaterThanOrEqual(41.5);
      expect(b.width).toBeGreaterThanOrEqual(43.5);
    }
    // Add is over the tab bar, not under it.
    const [a, tabs] = [(await add.boundingBox())!, (await page.locator(".kb-tabbar").boundingBox())!];
    expect(a.y + a.height).toBeLessThanOrEqual(tabs.y);
    // The page's own controls: Search inside the field is a word of the keyboard, View is in More.
    await expect(page.getByRole("button", { name: "View", exact: true })).toHaveCount(0);
  });

  test("Add stays off the last document when the list is at its end", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&folder=pm`);
    const last = page.locator(".kb-lib__row").last();
    await expect(last).toBeVisible();
    await page.locator("#main > .view").evaluate((el) => el.scrollTo(0, el.scrollHeight));
    await expect(async () => {
      const box = await boxesOf(page, { add: ".kb-lib__add" }, { first: true });
      const row = (await last.boundingBox())!;
      expect(row.y + row.height).toBeLessThanOrEqual(box.add.y + 0.5);
    }).toPass(SETTLE);
  });

  test("More holds the views, the order and Compact rows; both write the URL", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    const open = () => page.locator(".kb-lib__head").getByRole("button", { name: "More", exact: true }).click();
    const sheet = page.getByRole("dialog", { name: "More" });
    await open();
    await expect(sheet.getByRole("checkbox", { name: "Compact rows" })).toBeVisible();
    await sheet.locator('[data-kb-sort="words"]').click();
    await expect(page).toHaveURL(/sort=words/);
    // An order leaves the sheet open; a view is what it was opened for, and closes it.
    await sheet.locator('[data-kb-view="grid"]').click();
    await expect(page).toHaveURL(/view=grid/);
    await expect(sheet).toHaveCount(0);
  });

  test("inside a folder the verbs live in the More sheet with their data-kb-act hooks", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&folder=pm`);
    const open = () => page.locator(".kb-lib__head").getByRole("button", { name: "More", exact: true }).click();
    await open();
    const sheet = page.getByRole("dialog", { name: "More" });
    const exact = sheet.locator('[data-kb-act="folder-exact"]');
    await expect(exact).toBeVisible();
    await expect(exact).toHaveAttribute("aria-pressed", "false");
    for (const act of ["rename-folder", "folder-zip", "folder-ebook"]) await expect(sheet.locator(`[data-kb-act="${act}"]`)).toBeVisible();
    await exact.click();
    await expect(page).toHaveURL(/folder_exact=1/);
    // the sheet closed on the action; the rename modal opens from the same hook
    await expect(sheet).toHaveCount(0);
    await open();
    await sheet.locator('[data-kb-act="rename-folder"]').click();
    await expect(page.locator("dialog.kb-move")).toBeVisible();
  });

  test("the gutter is 12 px: content at least 358 wide, nothing scrolls sideways", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&view=grid`);
    await expect(grid(page)).toBeVisible();
    const w = await page.locator(".gallery").evaluate((el) => {
      const cs = getComputedStyle(el);
      return el.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
    });
    expect(w).toBeGreaterThanOrEqual(358);
    expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
  });

  test("the first card is --kb-card-h tall, a compact 132, and the stride follows it", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&view=grid`);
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

  test("Table rows do not overlap (Q3: the stride is measured, not 32 px)", async ({ page }) => {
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

  test("a row of the list is 60 px, its \"...\" a 44 px target that opens a sheet", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&folder=pm`);
    const row = page.locator(".kb-lib__row").first();
    await expect(row).toBeVisible();
    expect(Math.round((await row.boundingBox())!.height)).toBe(60);
    const more = row.getByRole("button", { name: /^More for / });
    const b = (await more.boundingBox())!;
    expect(b.width).toBeGreaterThanOrEqual(43.5);
    expect(b.height).toBeGreaterThanOrEqual(43.5);
    await more.click();
    await expect(page.locator("[data-kb-sheet]").getByRole("button", { name: "Download" })).toBeVisible();
    await expect(page).not.toHaveURL(/\/a\/canon\//);
  });
});

test.describe("library filters and paging (390x760)", () => {
  test.use({ viewport: { width: 390, height: 760 }, ...TOUCH });

  test("the filters in force are drawn with one way to clear them, and the Filter icon counts them", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&tags=pm,kitchen`);
    const active = page.getByRole("group", { name: "Filters in force" });
    await expect(active.getByRole("button", { name: /^Remove filter: / })).toHaveCount(2);
    await expect(page.locator(".kb-lib__head .kb-ibtn__badge")).toHaveText("2");
    for (const el of await active.getByRole("button").all()) expect((await el.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
    await active.getByRole("button", { name: "Clear filter" }).click();
    await expect(page).not.toHaveURL(/tags=/);
    await expect(active).toHaveCount(0);
  });

  test("grouped Library 'load more' is full width and 44 px tall when the server has another page", async ({ page }) => {
    await page.route(/\/api\/kb\/canon\/docs\?/, async (route) => {
      const res = await route.fetch();
      const json = await res.json();
      await route.fulfill({ response: res, json: { ...json, has_more: true } });
    });
    await page.goto(`${BASE}/?kb=canon&view=grid&group=folder`);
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
  const filter = (page: Page) => page.locator(".kb-search .kb-lib__head").getByRole("button", { name: /^Filter/ });
  const sheet = (page: Page) => page.getByRole("dialog", { name: "Filter" });

  test("the field has a line of its own, 44 px with 16 px letters; the Filter icon beside the title counts", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code`);
    const input = page.locator(".kb-search__input");
    await expect(filter(page)).toBeVisible();
    expect((await page.locator(".kb-search__box").boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    expect((await input.boundingBox())!.width).toBeGreaterThanOrEqual(200);
    expect(await input.evaluate((el) => getComputedStyle(el).fontSize)).toBe("16px");
    expect(await input.getAttribute("enterkeyhint")).toBe("search");
    const f = (await filter(page).boundingBox())!;
    expect(Math.min(f.width, f.height)).toBeGreaterThanOrEqual(43.5);
    await expect(page.locator(".kb-lib__head .kb-ibtn__badge")).toHaveText("1");
  });

  for (const width of [360, 390]) {
    test(`the five kinds are chips of 44 px on two lines, none at the side (${width} px)`, async ({ page }) => {
      await page.setViewportSize({ width, height: 760 });
      // The e2e daemon has no conversations, and boards only when another spec made one: both are put in here.
      await page.route("**/api/kbs", async (route) => {
        const res = await route.fetch();
        const body = await res.json();
        await route.fulfill({ response: res, json: [...body, { ...body[0], name: "talks", kind: "sessions" }] });
      });
      await page.route("**/api/slates", (route) => route.fulfill({ json: [{ ...SLATE, slug: "garden" }] }));
      await page.goto(`${BASE}/search?kb=canon&q=kitchen`);
      const kinds = page.getByRole("group", { name: "What to look for" });
      await expect(kinds.getByRole("button")).toHaveText(["All", "Documents", "Conversations", "Memories", "Boards"]);
      const boxes = await kinds.getByRole("button").evaluateAll((els) => els.map((e) => e.getBoundingClientRect().toJSON() as Box0 & { top: number }));
      for (const b of boxes) {
        expect(b.height).toBeGreaterThanOrEqual(43.5);
        expect(b.x).toBeGreaterThanOrEqual(0);
        expect(b.x + b.width).toBeLessThanOrEqual(width);
      }
      expect(new Set(boxes.map((b) => Math.round(b.top))).size).toBe(2);
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
      // The choices of a kind have a line of their own, inside the page too.
      await kinds.getByRole("button", { name: "Conversations" }).click();
      for (const name of [/^When: /, /^Project: /]) {
        const b = (await page.getByRole("button", { name }).boundingBox())!;
        expect(b.height).toBeGreaterThanOrEqual(43.5);
        expect(b.x + b.width).toBeLessThanOrEqual(width);
      }
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
    });
  }

  test("the filters in force are one line that scrolls, each a 44 px target", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code&tags=pm`);
    const row = page.getByRole("group", { name: "Filters in force" });
    await expect(row.getByRole("button", { name: /^Remove filter: / })).toHaveCount(2);
    expect(await row.evaluate((el) => getComputedStyle(el).flexWrap)).toBe("nowrap");
    for (const el of await row.getByRole("button").all()) expect((await el.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    await row.getByRole("button", { name: "Clear filter" }).click();
    await expect(page).not.toHaveURL(/caps=|tags=/);
  });

  test("'Show more' is a 44 px target when a full page of hits came back", async ({ page }) => {
    await page.route(/\/api\/search\?/, async (route) => {
      if (new URL(route.request().url()).searchParams.get("scope") === "all") return route.continue();
      const res = await route.fetch();
      const json = await res.json();
      const first = json.hits?.[0];
      if (!first) throw new Error("the canon search returned no hit to replicate");
      const hits = Array.from({ length: 20 }, (_, i) => ({ ...first, id: `${first.id}-${i}` }));
      return route.fulfill({ response: res, json: { ...json, hits } });
    });
    await page.goto(`${BASE}/search?kb=canon&caps=code&limit=20`);
    const more = page.getByRole("button", { name: "Show more" });
    await more.scrollIntoViewIfNeeded();
    expect((await more.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
  });

  test("a close request closes the Filter sheet exactly once (one watcher made, none left)", async ({ page }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}/search?kb=canon&folder=pm`);
    const cw = () => page.evaluate(() => {
      const c = (window as unknown as { __cw: { made: number; live: number } }).__cw;
      return { made: c.made, live: c.live };
    });
    await filter(page).click();
    await expect(sheet(page)).toBeVisible();
    expect(await cw()).toEqual({ made: 1, live: 1 });
    await page.evaluate(() =>
      (window as unknown as { __cw: { instances: { alive: boolean; requestClose(): void }[] } }).__cw.instances
        .filter((w) => w.alive)
        .at(-1)!
        .requestClose(),
    );
    await expect(sheet(page)).toHaveCount(0);
    expect(await cw()).toEqual({ made: 1, live: 0 });
  });

  test("Filter opens a sheet with the folders at 44 px; Escape closes it once", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&folder=pm`);
    await filter(page).click();
    await expect(sheet(page)).toBeVisible();
    const row = sheet(page).locator(".rail-folder").first();
    await expect(row).toBeVisible();
    expect((await row.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    await page.keyboard.press("Escape");
    await expect(sheet(page)).toHaveCount(0);
  });

  test("autofocus only without a query", async ({ page }) => {
    const focused = () => page.evaluate(() => document.activeElement?.classList.contains("kb-search__input") === true);
    await page.goto(`${BASE}/search?kb=canon&q=kitchen`);
    await expect(page.locator(".kb-search__input")).toBeVisible();
    expect(await focused()).toBe(false);
    await page.goto(`${BASE}/search?kb=canon`);
    await expect.poll(focused).toBe(true);
  });

  test("with the soft keyboard up (vvh 480) the field and the first result are inside the visual viewport", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code`);
    await page.locator(".kb-search-card").first().waitFor({ state: "visible", timeout: 20_000 });
    await page.locator(".kb-search__input").focus();
    await keyboard(page, 390, 760, 480);
    const input = (await page.locator(".kb-search__input").boundingBox())!;
    const first = (await page.locator(".kb-search-card").first().boundingBox())!;
    expect(input.y + input.height).toBeLessThanOrEqual(480);
    expect(first.y).toBeLessThan(480);
  });

  test("a row is as wide as the page and is the link to its document", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&q=incident`);
    const row = page.locator(".kb-search-card").first();
    await expect(row).toBeVisible();
    const b = (await row.boundingBox())!;
    expect(b.width).toBeGreaterThanOrEqual(360);
    await page.mouse.click(b.x + b.width - 4, b.y + b.height - 4);
    await expect(page).toHaveURL(/\/a\/canon\//);
  });
});

test.describe("desktop (1280x800) is what it was", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("Library cards: 196 px high, the gutter of the page, no floating Add", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon&folder=pm&view=grid`);
    await expect(grid(page)).toBeVisible();
    expect(Math.round((await grid(page).boundingBox())!.height)).toBe(196);
    expect(await page.locator(".gallery").evaluate((el) => getComputedStyle(el).paddingLeft)).toBe("16px");
    expect(await page.locator(".virtual-grid").evaluate((el) => el.style.getPropertyValue("--kb-card-h"))).toBe("");
    await expect(page.locator(".kb-lib__add")).toHaveCount(1);
    await expect(page.locator(".kb-lib__add--float")).toHaveCount(0);
  });

  test("Search: one column in the middle, Filter with its word beside the kinds", async ({ page }) => {
    await page.goto(`${BASE}/search?kb=canon&caps=code`);
    await expect(page.locator(".kb-search .kb-lib__tools").getByRole("button", { name: "Filter, 1 in force" })).toHaveText("Filter (1)");
    const b = (await page.locator(".kb-search").boundingBox())!;
    expect(b.width).toBeLessThanOrEqual(960);
    expect(Math.abs(b.x - (1280 - b.x - b.width))).toBeLessThanOrEqual(16);
  });
});

// ---- caps -------------------------------------------------------------------------------------------------

type Dim = { h?: number; w?: number; y?: number };
type CapRow = { surface: string; size: string; keyboard: string; region: string; owner: string; kind: string; cap: Dim | null; enforced: Dim | null };
/** One row of `GET /api/slates`, as empty as it can be. */
const SLATE = {
  head_seq: 0,
  generation: 1,
  updated_unix: 1,
  closed: false,
  topics: [],
  counts: { now: 0, warn: 0, hand_unack: 0, ask_open: 0, take_live: 0, take_stale: 0, take_contested: 0, found: 0, idea: 0, tried: 0 },
  ask_for_you: 0,
  sessions_served: 0,
  generation_posts: 0,
};
type Box0 = { x: number; y: number; width: number; height: number };

const CAPS = JSON.parse(readFileSync(join(__dirname, "fixtures", "phone2-caps.json"), "utf8")) as { rows: CapRow[] };
const mine = CAPS.rows.filter((r) => r.owner === "LIB");
const asSize = (s: string): Size => {
  const [width, height] = s.split("x").map(Number);
  return { width, height };
};

const LIBRARY: Record<string, Region> = {
  spine: { sel: ".kb-head" },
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
  "search input": { sel: ".kb-search input, .kb-head input" },
  "first result": { sel: ".kb-search-card" },
  "tab bar": { sel: ".kb-tabbar" },
};

const SURFACES: { surface: string; qs: string; ready: string; regions: Record<string, Region>; keyboard?: boolean; path?: string }[] = [
  { surface: "library-grid", qs: "&view=grid", ready: ".kb-card", regions: LIBRARY },
  { surface: "library-list", qs: "&view=list", ready: ".list-row:not(.list-row--head)", regions: LIBRARY },
  { surface: "library-press", qs: "&view=press", ready: '[data-testid="frontpage"]', regions: LIBRARY },
  { surface: "search", qs: "&caps=code", ready: ".kb-search-card", regions: SEARCH, keyboard: true, path: "/search" },
];

// Regions that MUST be measurable on a surface: a selector that stops matching (a rename, a removed node) would
// otherwise skip its cap rows silently. Regions legitimately absent on a surface (cards in the Table view, rows in
// the Cards view) are not listed.
const MUST_EXIST: Record<string, string[]> = {
  "library-grid": ["gallery body", "first card", "cards"],
  "library-list": ["gallery body", "index rows", "index head"],
  "library-press": ["gallery body"],
  search: ["search page", "search input", "first result"],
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
      // A board another spec made would add a chip, and with it a line, to Search.
      if (s.surface === "search") await page.route("**/api/slates", (route) => route.fulfill({ json: [] }));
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
    });
  }
});
