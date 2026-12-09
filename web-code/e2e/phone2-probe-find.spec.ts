import { test, type Page } from "@playwright/test";
import { BASE, REPO_NAME } from "./helpers";
import { SIZES, attachAggregate, probeSurface, type Region } from "./phone2-probe";
import { SESSION_DIFF_PATH, mockSessionDiff } from "./phone2-find-mocks";

// PHUI2 unit 0b - find surfaces probe (kb-code): Search, branches, todos, compare, session diff. The
// session diff route has no session in the fixture (transcripts are disabled in the e2e daemon), so PH2-CFIND
// route-mocks `GET /api/session-diff` (`phone2-find-mocks.ts`). PH2-CFIND also fixed the null rows of the
// other pages: only Search carries `id="main"`, so each page is measured by its own root class. Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const goto = (path: string, ready = ".kbc-topbar") => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}${path}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};
const BASE_REGIONS: Record<string, Region> = {
  topbar: { sel: ".kbc-topbar" },
  main: { sel: "#main, main" },
  "page header": { sel: ".kbc-pageheader, [data-kbc-pageheader]" },
};

test("find: search page with the keyboard", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "c-search",
    open: goto("/search?q=fixture", ".kbc-searchpage__input"),
    regions: {
      ...BASE_REGIONS,
      head: { sel: ".kbc-searchpage__head" },
      input: { sel: ".kbc-searchpage__input" },
      rows: { sel: ".kbc-searchpage [role=option], .kbc-searchpage li", all: true },
      // PH2-CFIND: the paper's aim is the top (y) of the first RESULT row, not the head's height.
      "first result": { sel: ".kbc-searchpage .kbc-search__row" },
    },
    keyboard: true,
    beforeKeyboard: async (p) => {
      await p.locator(".kbc-searchpage__input").first().focus().catch(() => undefined);
    },
  });
});

const PAGES: { name: string; path: string; root: string; rows: string; mock?: boolean }[] = [
  { name: "branches", path: `/r/${REPO_NAME}/~branches`, root: ".kbc-branches", rows: ".kbc-branches [data-kbc-bfact], .kbc-branches [data-kbc-ranked-row]" },
  { name: "todos", path: `/r/${REPO_NAME}/~todos`, root: ".kbc-todos", rows: ".kbc-todos__item" },
  { name: "compare", path: `/r/${REPO_NAME}/~compare?from=main&to=feature-x`, root: ".kbc-compare", rows: ".kbc-compare__commit, .kbc-filechange" },
  { name: "session-diff", path: SESSION_DIFF_PATH, root: ".kbc-sessiondiff", rows: ".kbc-sessiondiff__files li", mock: true },
];
for (const pg of PAGES) {
  test(`find: ${pg.name}`, async ({ page }, info) => {
    if (pg.mock) await mockSessionDiff(page);
    await probeSurface(page, info, {
      surface: `c-${pg.name}`,
      open: goto(pg.path, pg.root),
      regions: {
        ...BASE_REGIONS,
        main: { sel: pg.root },
        "page header": { sel: ".kbc-page-head" },
        rows: { sel: pg.rows, all: true },
        buttons: { sel: `${pg.root} button`, all: true },
      },
    });
  });
}

test("kb-code find probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
