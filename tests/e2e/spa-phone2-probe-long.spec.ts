import { expect, test, type Page } from "./test";
import { BASE } from "./helpers";
import { SIZES, answer, attachAggregate, cornerSamples, cornerSummary, noHorizontalOverflow, probeSurface, sweepTargets, table, take, type Region, type Row } from "./fixtures/phone2-probe";

// PHUI2 unit 0b - the long pages probe (web): Settings (every tab), atlas, history, canvas. Answers Q5
// (is the Config save bar covered by the tab bar?), Q6 (after tapping an atlas dot, is the inspector
// inside the viewport?) and Q9 (per Settings tab: scrollWidth - clientWidth of the panel). A tab that
// does not exist for this caller (the terminal tabs need an admitted caller) reports null.
// Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });
test.setTimeout(240_000); // many sizes x states per test; a slow seed must not cut a probe short

const TABS = ["overview", "live", "slo", "errors", "quarantine", "excluded", "shares", "config", "users", "admin", "pipeline", "traffic", "preferences", "census", "terminal-commands", "terminal"];

const goto = (path: string, ready: string) => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}${path}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};

test("settings: every tab, Q9 panel overflow", async ({ page }, info) => {
  const size = SIZES[0];
  await page.setViewportSize(size);
  const rows: Row[] = [];
  const regions: Record<string, Region> = {
    "tab strip": { sel: '[role="tablist"]' },
    tabs: { sel: '[role="tablist"] [role="tab"]', all: true },
    panel: { sel: '[role="tabpanel"]' },
    "tab bar": { sel: ".kb-tabbar" },
  };
  for (const id of TABS) {
    await page.goto(`${BASE}/settings?probe=${id}#${id}`);
    await page.locator('[role="tabpanel"]').first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
    await page.waitForTimeout(500);
    const m = await page.evaluate(() => {
      const p = document.querySelector<HTMLElement>('[role="tabpanel"]');
      const active = document.querySelector('[role="tab"][aria-selected="true"]');
      if (!p) return null;
      return { scrollW: p.scrollWidth, clientW: p.clientWidth, active: active?.textContent?.trim() ?? null, page: document.documentElement.scrollWidth - window.innerWidth };
    });
    await take(page, rows, `settings-${id}`, size, "closed", regions);
    answer(9, `web ${size.width}x${size.height} settings tab ${id}: ${m ? `panel scrollWidth-clientWidth=${m.scrollW - m.clientW} page overflow=${m.page} active tab "${m.active}"` : "null (no tab panel)"}`);
  }
  console.log(table(rows));
  await info.attach("phone2-settings-tabs.json", { body: JSON.stringify(rows, null, 2), contentType: "application/json" });
});

test("settings: Config tab, Q5 save bar against the tab bar", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "settings-config",
    open: goto("/settings#config", ".cfg__bar"),
    regions: { "save bar": { sel: ".cfg__bar" }, "save button": { sel: ".cfg__save" }, "tab bar": { sel: ".kb-tabbar" }, panel: { sel: '[role="tabpanel"]' }, "daemon banner": { sel: ".kb-daemon-down" } },
    after: async (p, size) => {
      const sz = `${size.width}x${size.height}`;
      const r = await p.evaluate(() => {
        const bar = document.querySelector<HTMLElement>(".cfg__bar");
        const tab = document.querySelector<HTMLElement>(".kb-tabbar");
        if (!bar || !tab) return null;
        const b = bar.getBoundingClientRect();
        const t = tab.getBoundingClientRect();
        const vh = window.innerHeight;
        return { barTop: Math.round(b.top), barBottom: Math.round(b.bottom), tabTop: Math.round(t.top), vh, overlap: Math.round(Math.min(b.bottom, t.bottom) - Math.max(b.top, t.top)) };
      });
      const c = await cornerSamples(p, ".cfg__bar");
      answer(5, `web ${sz} config save bar ${r ? `top=${r.barTop} bottom=${r.barBottom} | tab bar top=${r.tabTop} (viewport ${r.vh}) | geometric overlap ${r.overlap}px` : "null"} | elementFromPoint at the bar's corners and centre: ${cornerSummary(c)}`);
    },
  });
});

test("atlas: Q6 inspector after tapping a dot", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "atlas",
    open: goto("/?view=atlas", ".atlas__canvas"),
    regions: { canvas: { sel: ".atlas__canvas" }, header: { sel: ".atlas__header" }, "header buttons": { sel: ".atlas__density", all: true }, "tab bar": { sel: ".kb-tabbar" } },
    after: async (p, size) => {
      const sz = `${size.width}x${size.height}`;
      const canvas = p.locator(".atlas__canvas");
      const first = await canvas.getAttribute("data-first-dot").catch(() => null);
      const box = await canvas.boundingBox().catch(() => null);
      if (!first || !box) {
        answer(6, `web ${sz} null (no atlas canvas or no placed dot)`);
        return;
      }
      const [lx, ly] = first.split(",").map(Number);
      // The canvas "contains" its 600x360 space (lib/atlasFit.ts): one scale, centred.
      const s = Math.min(box.width / 600, box.height / 360);
      // Nothing is chosen: the phone draws no details at all.
      await expect(p.locator(".kb-atlas-insp")).toHaveCount(0);
      await canvas.tap({ position: { x: (box.width - 600 * s) / 2 + lx * s, y: (box.height - 360 * s) / 2 + ly * s } });
      // The details come up in a sheet, on screen, and stay up after the tap.
      const sheet = p.locator(".kb-sheet");
      await expect(sheet.locator(".kb-atlas-insp__btn--primary")).toBeInViewport();
      await p.waitForTimeout(500);
      await expect(sheet).toBeVisible();
      expect(await sweepTargets(p, ".kb-sheet", [".kb-sheet__handle"]), `${sz} atlas sheet targets under 44 px`).toEqual([]);
      const m = await p.evaluate(() => {
        const i = document.querySelector<HTMLElement>(".kb-sheet");
        if (!i) return null;
        const r = i.getBoundingClientRect();
        return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height), right: Math.round(r.right), bottom: Math.round(r.bottom), vw: window.innerWidth, vh: window.innerHeight };
      });
      answer(6, m ? `web ${sz} inspector ${m.x},${m.y} ${m.w}x${m.h} | viewport ${m.vw}x${m.vh} | inside viewport ${m.x >= 0 && m.y >= 0 && m.right <= m.vw && m.bottom <= m.vh} | bottom overflow ${m.bottom - m.vh}px` : `web ${sz} null (no inspector appeared after the tap)`);
      console.log(`PHUI2-PROBE overflow atlas ${sz} ${await noHorizontalOverflow(p)}`);
    },
  });
});

test("history and canvas views", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "history",
    open: goto("/?view=history", ".kb-head"),
    regions: { spine: { sel: ".kb-head" }, body: { sel: ".body" }, tabs: { sel: '[role="tab"]', all: true }, "tab bar": { sel: ".kb-tabbar" } },
  });
  await probeSurface(page, info, {
    surface: "canvas",
    open: goto("/?view=canvas", ".kb-head"),
    regions: { spine: { sel: ".kb-head" }, body: { sel: ".body" }, "tab bar": { sel: ".kb-tabbar" } },
  });
});

test("long probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
