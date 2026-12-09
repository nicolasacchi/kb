import { test, type Page } from "@playwright/test";
import { BASE, REPO_NAME } from "./helpers";
import { SIZES, attachAggregate, probeSurface, type Region } from "./phone2-probe";

// PHUI2 unit 0b - find surfaces probe (kb-code): Search, branches, todos, compare, session diff. The
// session diff route has no session in the fixture (transcripts are disabled in the e2e daemon), so it
// reports null rows. Measurement only.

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
    },
    keyboard: true,
    beforeKeyboard: async (p) => {
      await p.locator(".kbc-searchpage__input").first().focus().catch(() => undefined);
    },
  });
});

for (const [name, path] of [
  ["branches", `/r/${REPO_NAME}/~branches`],
  ["todos", `/r/${REPO_NAME}/~todos`],
  ["compare", `/r/${REPO_NAME}/~compare?from=main&to=feature-x`],
  ["session-diff", `/session/none/diff?repo=${REPO_NAME}`],
] as const) {
  test(`find: ${name}`, async ({ page }, info) => {
    await probeSurface(page, info, {
      surface: `c-${name}`,
      open: goto(path),
      regions: { ...BASE_REGIONS, rows: { sel: "#main li, #main tr, main li, main tr", all: true }, buttons: { sel: "#main button, main button", all: true } },
    });
  });
}

test("kb-code find probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
