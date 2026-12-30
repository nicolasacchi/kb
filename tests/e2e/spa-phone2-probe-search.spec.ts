import { test } from "./test";
import { BASE } from "./helpers";
import { SIZES, answer, attachAggregate, boxOf, probeSurface, type Region } from "./fixtures/phone2-probe";

// PHUI2 unit 0b - Search probe (web). Answers Q10: input width and the chrome above the
// first result at 390. Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });
test.setTimeout(240_000); // many sizes x states per test; a slow seed must not cut a probe short

const REGIONS: Record<string, Region> = {
  spine: { sel: ".kb-head" },
  "search page": { sel: ".kb-search" },
  "search input": { sel: ".kb-search input, .kb-head input" },
  kinds: { sel: ".kb-search .kb-lib__tools" },
  "first result": { sel: ".kb-search-card" },
  "tab bar": { sel: ".kb-tabbar" },
};

test("search: results page with the keyboard", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "search",
    open: async (p) => {
      await p.goto(`${BASE}/search?kb=canon&caps=code`);
      await p.locator(".kb-search-card").first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
    },
    regions: REGIONS,
    keyboard: true,
    beforeKeyboard: async (p) => {
      await p.locator(".kb-search input, .kb-head input").first().focus().catch(() => undefined);
    },
    after: async (_p, size, rs) => {
      const input = boxOf(rs, "search", size, "search input");
      const first = boxOf(rs, "search", size, "first result");
      answer(10, `web ${size.width}x${size.height} input width ${input ? input.w : null}px | chrome above first result ${first ? first.y : null}px`);
    },
  });
});

test("search probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
