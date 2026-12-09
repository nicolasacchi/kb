import { test } from "@playwright/test";
import { BASE } from "./helpers";
import { SIZES, answer, attachAggregate, boxOf, probeSurface, type Region } from "./fixtures/phone2-probe";

// PHUI2 unit 0b - Search probe (web). Answers Q10: input width, ViewBar rows, and the chrome above the
// first result at 390. Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });
test.setTimeout(240_000); // many sizes x states per test; a slow seed must not cut a probe short

const REGIONS: Record<string, Region> = {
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
    after: async (p, size, rs) => {
      const rowsInBar = await p.evaluate(() => {
        const bar = document.querySelector("[data-kb-viewbar]");
        if (!bar) return null;
        const tops = new Set<number>();
        for (const c of bar.querySelectorAll<HTMLElement>(".kb-viewbar__lead, .kb-viewbar__clusters")) tops.add(Math.round(c.getBoundingClientRect().top));
        return tops.size;
      });
      const input = boxOf(rs, "search", size, "search input");
      const first = boxOf(rs, "search", size, "first result");
      answer(10, `web ${size.width}x${size.height} input width ${input ? input.w : null}px | ViewBar rows ${rowsInBar} | chrome above first result ${first ? first.y : null}px`);
    },
  });
});

test("search probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
