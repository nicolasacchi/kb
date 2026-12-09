import { test } from "@playwright/test";
import { BASE } from "./helpers";
import { SIZES, answer, attachAggregate, cornerSamples, cornerSummary, noHorizontalOverflow, probeSurface, sweepTargets, type Region } from "./fixtures/phone2-probe";
import { ARTIFACT } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - reader title bar and strips probe (web). Answers Q2 (does .kb-ctxbar clip or scroll its
// 40 px children?) and, for the bar, Q15 (do elementFromPoint corner samples hit the right control?).
// Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const REGIONS: Record<string, Region> = {
  spine: { sel: ".kb-head" },
  "context bar": { sel: ".kb-ctxbar" },
  "context bar children": { sel: ".kb-ctxbar > *", all: true },
  "context bar buttons": { sel: ".kb-ctxbar [data-kb-act]", all: true },
  crumb: { sel: ".kb-ctxbar__crumb" },
  "position label": { sel: ".kb-ctxbar__pos" },
  "more button": { sel: '[data-kb-act="more"]' },
  "reader tools button": { sel: '[data-kb-act="inspect"]' },
  "full screen toggle": { sel: ".kb-immersive-toggle" },
  "artifact frame": { sel: ".detail__frame" },
  "tab bar": { sel: ".kb-tabbar" },
};

test("reader bar: context bar and strips", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "reader-bar",
    open: async (p) => {
      await p.goto(`${BASE}${ARTIFACT}`);
      await p.locator(".kb-ctxbar").waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
    },
    regions: REGIONS,
    after: async (p, size) => {
      const sz = `${size.width}x${size.height}`;
      const bar = await p.evaluate(() => {
        const el = document.querySelector<HTMLElement>(".kb-ctxbar");
        if (!el) return null;
        const cs = getComputedStyle(el);
        const kids = [...el.children].map((c) => {
          const r = c.getBoundingClientRect();
          return { h: Math.round(r.height * 10) / 10, w: Math.round(r.width * 10) / 10, bottom: Math.round((r.bottom - el.getBoundingClientRect().top) * 10) / 10, right: Math.round((r.right - el.getBoundingClientRect().left) * 10) / 10 };
        });
        return {
          h: Math.round(el.getBoundingClientRect().height * 10) / 10,
          scrollW: el.scrollWidth,
          clientW: el.clientWidth,
          scrollH: el.scrollHeight,
          clientH: el.clientHeight,
          overflowX: cs.overflowX,
          overflowY: cs.overflowY,
          maxChildH: Math.max(0, ...kids.map((k) => k.h)),
          maxChildBottom: Math.max(0, ...kids.map((k) => k.bottom)),
          maxChildRight: Math.max(0, ...kids.map((k) => k.right)),
        };
      });
      answer(
        2,
        bar
          ? `web ${sz} .kb-ctxbar h=${bar.h} overflow-x=${bar.overflowX} overflow-y=${bar.overflowY} scrollWidth-clientWidth=${bar.scrollW - bar.clientW} scrollHeight-clientHeight=${bar.scrollH - bar.clientH} tallest child ${bar.maxChildH}px, lowest child bottom ${bar.maxChildBottom}px (bar ${bar.h}), rightmost child edge ${bar.maxChildRight}px (bar ${bar.clientW})`
          : `web ${sz} null (no .kb-ctxbar)`,
      );
      for (const sel of ['[data-kb-act="more"]', '[data-kb-act="inspect"]', ".kb-ctxbar [data-kb-act]"]) {
        answer(15, `web ${sz} reader bar corners ${sel}: ${cornerSummary(await cornerSamples(p, sel))}`);
      }
      const small = await sweepTargets(p, ".kb-ctxbar");
      console.log(`PHUI2-PROBE sweep reader-bar ${sz} ${small.length} boxes under 44: ${small.map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
      console.log(`PHUI2-PROBE overflow reader-bar ${sz} ${await noHorizontalOverflow(p)}`);
    },
  });
});

test("reader bar probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
