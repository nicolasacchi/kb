import { test, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { SIZES, answer, attachAggregate, noHorizontalOverflow, probeSurface, sweepTargets, type Region } from "./fixtures/phone2-probe";
import { cleanupPhone2, seedPhone2, type Phone2Seed } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - triage surfaces probe (web): inbox, memory, notes, lists, list detail, ambient and the
// corkboard. Answers Q7 (the Memory row's title width at 390 with its link strip open). Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

let seed: Phone2Seed | null = null;
test.beforeAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  seed = await seedPhone2(request).catch(() => null);
  console.log(`PHUI2-PROBE seed triage: comments=${seed?.commentIds.length ?? "null"} list=${seed?.list ? "ok" : "null"} missing=${seed?.missing.join(",") || "none"}`);
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  await cleanupPhone2(request, seed);
  await request.dispose();
});

const goto = (path: string, ready: string) => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}${path}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};
const SPINE: Region = { sel: ".kb-head" };
const TABBAR: Region = { sel: ".kb-tabbar" };

test("triage: inbox (unread comments seeded)", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "inbox",
    open: goto("/inbox", ".inbox-view"),
    regions: { spine: SPINE, page: { sel: ".inbox-view" }, head: { sel: ".inbox-view__head" }, items: { sel: ".inbox-list > li", all: true }, "tab bar": TABBAR },
    after: async (p, size) => {
      const small = await sweepTargets(p, ".inbox-view");
      console.log(`PHUI2-PROBE sweep inbox ${size.width}x${size.height} ${small.length} boxes under 44: ${small.slice(0, 12).map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
    },
  });
});

test("triage: memory, Q7 row title with the strip open", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "memory",
    open: goto("/memory", '[data-testid="memory-view"]'),
    regions: {
      spine: SPINE,
      page: { sel: '[data-testid="memory-view"]' },
      rows: { sel: ".kb-mem__row", all: true },
      "row title": { sel: ".kb-mem__title" },
      "row link strip": { sel: ".kb-mem__links" },
      "tab bar": TABBAR,
    },
    after: async (p, size) => {
      const sz = `${size.width}x${size.height}`;
      const closed = await p.evaluate(() => Math.round(document.querySelector<HTMLElement>(".kb-mem__title")?.getBoundingClientRect().width ?? -1));
      await p.locator(".kb-mem__links-trigger").first().click({ timeout: 3000 }).catch(() => undefined);
      await p.waitForTimeout(300);
      const open = await p.evaluate(() => {
        const t = document.querySelector<HTMLElement>(".kb-mem__title");
        const pop = document.querySelector<HTMLElement>(".kb-mem__links-pop");
        return { title: t ? Math.round(t.getBoundingClientRect().width) : -1, pop: !!pop };
      });
      answer(7, `web ${sz} memory row title width ${closed < 0 ? null : closed}px (strip closed) -> ${open.title < 0 ? null : open.title}px (strip ${open.pop ? "open" : "did not open"})`);
      await p.keyboard.press("Escape").catch(() => undefined);
    },
  });
});

test("triage: notes", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "notes",
    open: goto("/notes", '[data-testid="notes-view"]'),
    regions: { spine: SPINE, page: { sel: '[data-testid="notes-view"]' }, head: { sel: ".kb-notes__head" }, filters: { sel: ".kb-notes__filters" }, search: { sel: ".kb-notes__search" }, "tab bar": TABBAR },
    keyboard: true,
    beforeKeyboard: async (p) => {
      await p.locator(".kb-notes__search").first().focus().catch(() => undefined);
    },
  });
});

test("triage: lists and a list detail", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "lists",
    open: goto("/lists", '[data-testid="lists-view"]'),
    regions: { spine: SPINE, page: { sel: '[data-testid="lists-view"]' }, rows: { sel: '[data-testid="lists-view"] li', all: true }, "tab bar": TABBAR },
  });
  const path = seed?.list ? `/lists/${seed.list.kb}/${seed.list.id}` : "/lists/canon/phone2-no-list";
  await probeSurface(page, info, {
    surface: "list-detail",
    open: goto(path, ".kb-lists, [data-testid^=list]"),
    regions: { spine: SPINE, page: { sel: ".kb-lists, .kb-list" }, entries: { sel: ".kb-list__entry, .list-entry, [data-testid^=list-entry]", all: true }, "tab bar": TABBAR },
  });
});

test("triage: ambient and corkboard", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "ambient",
    open: goto("/ambient", '[data-testid="ambient-view"]'),
    regions: { page: { sel: '[data-testid="ambient-view"]' }, head: { sel: ".kb-ambient__head" }, grid: { sel: ".kb-ambient__grid" }, panels: { sel: ".kb-ambient__panel", all: true } },
    after: async (p, size) => console.log(`PHUI2-PROBE overflow ambient ${size.width}x${size.height} ${await noHorizontalOverflow(p)}`),
  });
  await probeSurface(page, info, {
    surface: "anchors",
    open: goto("/anchors", ".kb-head"),
    regions: { spine: SPINE, body: { sel: ".body" }, "tab bar": TABBAR },
  });
});

test("triage probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
