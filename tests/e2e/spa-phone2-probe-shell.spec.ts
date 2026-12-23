import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import {
  SIZES,
  answer,
  attachAggregate,
  noHorizontalOverflow,
  probeSurface,
  sweepTargets,
  type Region,
} from "./fixtures/phone2-probe";
import { seedHeaderPills, unseedHeaderPills, type HeaderSeed } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - shell probe (web): the Spine, bottom tab bar, NavSheet, Cmdk (keyboard 480/440), the
// capture sheet, the terminals hub list, both banners (Q8), the 915x412 touch pass (Q12), and the
// cascade proof (a sample :root:root phone rule beats a lazily loaded route stylesheet). Measurement
// only: no size is asserted. Rows print as `PHUI2-PROBE ...`; answers as `PHUI2-PROBE Qn ...`.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const SHELL: Record<string, Region> = {
  spine: { sel: ".kb-head", must: true },
  "spine menu": { sel: "[data-kb-spine-menu]" },
  "spine workspace": { sel: ".kb-head .kb-ws" },
  "spine search": { sel: '.kb-head [data-testid="spine-search"]' },
  "spine capture": { sel: '.kb-head [data-kb-act="capture"]' },
  "spine children": { sel: ".kb-head > *", all: true },
  "tab bar": { sel: ".kb-tabbar" },
  "tab bar tabs": { sel: ".kb-tabbar .kb-tabbar__tab", all: true },
  body: { sel: ".body" },
  "daemon banner": { sel: ".kb-daemon-down" },
  "new-build banner": { sel: '[data-testid="new-build-notice"]' },
};

let seeded: HeaderSeed | null = null;
test.beforeAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  seeded = await seedHeaderPills(request).catch(() => null);
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  await unseedHeaderPills(request, seeded);
  await request.dispose();
});

const home = async (page: Page): Promise<void> => {
  await page.goto(`${BASE}/`);
  await expect(page.locator(".kb-head")).toBeVisible();
};

test("shell: Library landing, Spine and tab bar", async ({ page }, info) => {
  const rows = await probeSurface(page, info, {
    surface: "shell-home",
    open: home,
    regions: SHELL,
    after: async (p, size) => {
      const small = await sweepTargets(p, ".kb-head, .kb-tabbar");
      const sz = `${size.width}x${size.height}`;
      console.log(`PHUI2-PROBE sweep shell-home ${sz} ${small.length} boxes under 44: ${small.map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
      console.log(`PHUI2-PROBE overflow shell-home ${sz} ${await noHorizontalOverflow(p)}`);
    },
  });
  expect(rows.length).toBeGreaterThan(0);
});

test("shell: NavSheet", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "nav-sheet",
    open: async (p) => {
      await home(p);
      await p.locator("[data-kb-spine-menu]").click();
      await p.locator("[data-kb-sheet]").waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
    },
    regions: {
      sheet: { sel: "[data-kb-sheet]" },
      "nav rows": { sel: "[data-kb-sheet] .kb-navlist__row", all: true },
      "sheet scroller": { sel: "[data-kb-sheet] .kb-navlist" },
      spine: { sel: ".kb-head" },
    },
  });
});

test("shell: Cmdk with the soft keyboard", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "cmdk",
    open: async (p) => {
      await home(p);
      await p.getByRole("button", { name: /open search/i }).first().click();
      await p.getByRole("dialog", { name: "search" }).waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
    },
    regions: {
      dialog: { sel: '[role="dialog"][aria-label="search"]' },
      input: { sel: '[role="dialog"][aria-label="search"] input' },
      list: { sel: ".cmdk__body" },
      rows: { sel: ".cmdk__body [role=option]", all: true },
    },
    keyboard: true,
    beforeKeyboard: async (p) => {
      await p.locator('[role="dialog"][aria-label="search"] input').first().focus().catch(() => undefined);
    },
  });
});

test("shell: capture sheet", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "capture-sheet",
    open: async (p) => {
      await home(p);
      await p.locator('.kb-head [data-kb-act="capture"]').click();
      await p.getByRole("dialog", { name: "capture files" }).waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
    },
    regions: {
      dialog: { sel: '[role="dialog"][aria-label="capture files"]' },
      "close button": { sel: '[role="dialog"][aria-label="capture files"] button[aria-label="close"]' },
      "dialog buttons": { sel: '[role="dialog"][aria-label="capture files"] button', all: true },
      "dialog fields": { sel: '[role="dialog"][aria-label="capture files"] :is(input, textarea, select)', all: true },
    },
    keyboard: true,
    beforeKeyboard: async (p) => {
      await p.locator('[role="dialog"][aria-label="capture files"] textarea').first().focus().catch(() => undefined);
    },
  });
});

function termRow(id: string, o: Record<string, unknown> = {}) {
  return {
    id,
    harness: "omp",
    cwd: "/synthetic",
    started_unix: 1760000000,
    resume_sid: null,
    pane_pid: 1,
    cols: 120,
    rows: 40,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: null,
    conf_version: 1,
    anchor_pid: null,
    stale: false,
    session_id: null,
    state: "working",
    blocked: false,
    ...o,
  };
}

test("shell: terminals hub list (baseline for the SHELL goldens)", async ({ page }, info) => {
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        terms: [
          termRow(TERM_ID),
          termRow("t-e2e-blocked", { harness: "claude", cwd: "/synthetic/project-with-a-long-name", blocked: true }),
          termRow("t-e2e-ended", { harness: "codex", cwd: "/synthetic/another-long-project-name", pane_dead: true }),
        ],
      }),
    });
  });
  await probeSurface(page, info, {
    surface: "hub",
    open: async (p) => {
      await p.goto(`${BASE}/terminals`);
      await p.locator('[data-testid="hub-row"]').first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
    },
    regions: {
      "hub header": { sel: ".kb-hub__head" },
      "hub filter row": { sel: '[data-testid="hub-chip"]', parent: true },
      "hub rows": { sel: '[data-testid="hub-row"]', all: true },
      launcher: { sel: '[data-testid="hub-new"]' },
      "tab bar": { sel: ".kb-tabbar" },
    },
  });
});

// Q8: both notices at once. The new-build notice needs the identity answer rewritten AFTER load plus a
// persisted pageshow (the bfcache-restore trigger); the daemon-down banner needs the SSE link lost for
// longer than its 3 s grace, which going offline does. A banner that does not show reports null.
test("Q8: both banners showing: heights and overlap", async ({ page, context }) => {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, build_sha: "feedfacefeedfacefeedfacefeedfacefeedface" } });
  });
  await home(page);
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true })));
  await page.locator('[data-testid="new-build-notice"]').waitFor({ state: "visible", timeout: 6000 }).catch(() => undefined);
  await context.setOffline(true);
  await page.waitForTimeout(4500);
  const m = await page.evaluate(() => {
    const box = (sel: string) => {
      const e = document.querySelector(sel);
      if (!e) return null;
      const r = e.getBoundingClientRect();
      return { x: r.x, y: r.y, w: r.width, h: r.height };
    };
    return { down: box(".kb-daemon-down"), build: box('[data-testid="new-build-notice"]'), spine: box(".kb-head"), tabbar: box(".kb-tabbar") };
  });
  await context.setOffline(false);
  const f = (b: { x: number; y: number; w: number; h: number } | null) => (b ? `${b.x},${b.y} ${b.w}x${b.h}` : "null");
  const overlap =
    m.down && m.build ? m.down.y < m.build.y + m.build.h && m.build.y < m.down.y + m.down.h && m.down.x < m.build.x + m.build.w && m.build.x < m.down.x + m.down.w : null;
  answer(8, `390x760 daemon-down ${f(m.down)} | new-build ${f(m.build)} | spine ${f(m.spine)} | tabbar ${f(m.tabbar)} | banners overlap each other ${overlap}`);
});

// Q12: which shell renders on a landscape phone (915x412, touch)?
test("Q12: 915x412 touch pass: which shell renders", async ({ page }) => {
  await page.setViewportSize({ width: 915, height: 412 });
  await home(page);
  const m = await page.evaluate(() => {
    const vis = (sel: string) => {
      const e = document.querySelector(sel);
      if (!e) return null;
      const r = e.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== "hidden";
    };
    return {
      doors: vis(".kb-head .kb-doors"),
      menu: vis("[data-kb-spine-menu]"),
      tabbar: vis(".kb-tabbar"),
      rail: vis(".body--with-rail > .kb-side"),
      coarse: window.matchMedia("(pointer: coarse)").matches,
    };
  });
  const shell = m.tabbar || m.menu ? "phone" : "desktop";
  answer(12, `web 915x412 touch -> ${shell} shell (doors ${m.doors}, spine menu ${m.menu}, tab bar ${m.tabbar}, filter rail ${m.rail}, coarse ${m.coarse})`);
});

// The cascade proof. The phone stylesheets are imported last in main.tsx, so they sit in the main
// bundled sheet; a route's own stylesheet loads later as its own <link>. A rule of EQUAL strength in a
// phone file would lose to that later sheet, which is why the convention is `:root:root .x`. This test
// (1) finds every phone stub in the main sheet and checks its custom property reaches :root at 390,
// (2) visits /ambient (its CSS is lazy), checks the main sheet precedes the lazy sheet in
// document.styleSheets, and (3) injects probe rules as the FIRST child of <head>: an equal-strength
// rule must lose to the lazy sheet (the control, so the proof is sensitive), a `:root:root` rule must win.
test("cascade proof: a :root:root phone rule beats a lazily loaded route stylesheet", async ({ page }) => {
  const STUBS = ["shell", "shell-overlays", "library", "reader-bar", "reader-tools", "reader-comments", "sessions", "slates", "triage", "inbox-capture", "long"];
  await home(page);
  const props = await page.evaluate((names) => {
    const cs = getComputedStyle(document.documentElement);
    return names.map((n) => [n, cs.getPropertyValue(`--phone2-${n}`).trim()] as const);
  }, STUBS);
  const unreached = props.filter(([, v]) => v !== "1").map(([n]) => n);
  expect(unreached, "every phone stub sheet reaches :root at 390 px").toEqual([]);

  await page.goto(`${BASE}/ambient`);
  await expect(page.locator('[data-testid="ambient-view"]')).toBeVisible({ timeout: 15_000 });
  const probe = await page.evaluate(() => {
    const sheets = [...document.styleSheets];
    const has = (s: CSSStyleSheet, needle: string): boolean => {
      try {
        return [...s.cssRules].some((r) => r.cssText.includes(needle));
      } catch {
        return false;
      }
    };
    const phoneIdx = sheets.findIndex((s) => has(s, "--phone2-shell"));
    const lazyIdx = sheets.findIndex((s) => has(s, ".kb-ambient__head"));
    // Probe rules, the FIRST child of <head>, so source order favours every other sheet.
    const style = document.createElement("style");
    style.textContent =
      "@media (max-width:860px){.kb-ambient__head{padding-bottom:19px}}" +
      "@media (max-width:860px){:root:root .kb-ambient__head{padding-bottom:23px}}";
    document.head.insertBefore(style, document.head.firstChild);
    const head = document.querySelector(".kb-ambient__head") as HTMLElement | null;
    const equalOnly = (() => {
      // The control: with only the equal-strength rule, what wins?
      style.textContent = "@media (max-width:860px){.kb-ambient__head{padding-bottom:19px}}";
      return head ? getComputedStyle(head).paddingBottom : null;
    })();
    style.textContent = "@media (max-width:860px){:root:root .kb-ambient__head{padding-bottom:23px}}";
    const strong = head ? getComputedStyle(head).paddingBottom : null;
    style.remove();
    return { phoneIdx, lazyIdx, count: sheets.length, equalOnly, strong };
  });
  console.log(`PHUI2-PROBE cascade sheets=${probe.count} phone-sheet-index=${probe.phoneIdx} lazy-ambient-sheet-index=${probe.lazyIdx} equal-strength-first-in-head=${probe.equalOnly} root-root-first-in-head=${probe.strong}`);
  expect(probe.phoneIdx, "the sheet holding the phone stubs is found").toBeGreaterThanOrEqual(0);
  expect(probe.lazyIdx, "the lazy ambient sheet is found").toBeGreaterThanOrEqual(0);
  expect(probe.phoneIdx, "the phone stubs precede the lazy route sheet, so a tie would lose").toBeLessThan(probe.lazyIdx);
  expect(probe.equalOnly, "control: an equal-strength rule loses to the lazy sheet").not.toBe("19px");
  expect(probe.strong, ":root:root beats the lazy sheet wherever it sits").toBe("23px");
});

test("shell probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
