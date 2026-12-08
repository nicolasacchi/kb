import { test, expect, type Page, type TestInfo } from "@playwright/test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { touchDrag } from "./fixtures/touch-drag";
import { BOX, mockView } from "./fixtures/conv-view-mock";

// PHUI0 - the phone layout PROBE. It documents today's chrome numbers and asserts
// nothing about sizes: every region is measured with getBoundingClientRect at three
// phone sizes, keyboard closed and with the layout and visual viewport shrunk to 480
// and 440 px (CDP Emulation.setDeviceMetricsOverride, the CVTYPE keyboard model; real
// Android keyboards are only approximated). The only failure is a region that must
// always exist being missing. Output: one JSON attachment per case, the aggregate
// `phone-layout.json`, and one aligned `PHUI0-PROBE` table in the log.
// CHROMIUM only; this spec name does not match PHONE_SPEC, so it runs on default chromium.

type Box = { x: number; y: number; w: number; h: number };
type Region = { sel: string; all?: boolean; parent?: boolean; must?: boolean };
type Row = { surface: string; size: string; keyboard: string; region: string; box: Box | null; boxes?: Box[] };

const SIZES = [
  { width: 390, height: 760 },
  { width: 360, height: 640 },
  { width: 412, height: 915 },
];
const KEYBOARDS = [480, 440];
const WATCH = ".kb-term-phone__watch";

const TERM_REGIONS: Record<string, Region> = {
  "sheet handle": { sel: ".kb-sheet__handle" },
  "header bar": { sel: ".kb-term-phone__bar" },
  "header extra row": { sel: ".kb-term-phone__extra" },
  "status row": { sel: ".kb-term-phone__sub" },
  watch: { sel: WATCH, must: true },
  "guard row": { sel: ".kb-drive__caption" },
  dock: { sel: ".kb-drive", must: true },
  "dock head": { sel: ".kb-drive__head" },
  keybar: { sel: ".kb-drive__keybar", must: true },
  "quick replies": { sel: ".kb-drive__replies" },
  composer: { sel: ".kb-drive__composer" },
  "composer rows": { sel: ".kb-drive__composer-row", all: true },
};
const CONV_REGIONS: Record<string, Region> = {
  ...TERM_REGIONS,
  "conv view": { sel: "[data-kb-convview]", must: true },
  "conv toolbar": { sel: '[data-testid="convview-bar"]', must: true },
  "conv chips": { sel: ".kb-convview__chips" },
  "conv scroll": { sel: '[data-testid="convview-scroll"]', must: true },
  "conv latest row": { sel: '[data-testid="convview-latest"]' },
  "conv footer": { sel: '[data-testid="convview-footer"]' },
  "conv banner": { sel: '[data-testid="convview-banner"]' },
};
const HUB_REGIONS: Record<string, Region> = {
  "hub header": { sel: ".kb-hub__head" },
  "hub filter row": { sel: '[data-testid="hub-chip"]', parent: true },
  "hub row": { sel: '[data-testid="hub-row"]', must: true },
  launcher: { sel: '[data-testid="hub-new"]', must: true },
};

const all: Row[] = [];

async function measure(page: Page, regions: Record<string, Region>): Promise<Record<string, { box: Box | null; boxes?: Box[] }>> {
  return page.evaluate((regs) => {
    const rect = (e: Element) => {
      const r = e.getBoundingClientRect();
      const q = (n: number) => Math.round(n * 10) / 10;
      return { x: q(r.x), y: q(r.y), w: q(r.width), h: q(r.height) };
    };
    const out: Record<string, { box: Box | null; boxes?: Box[] }> = {};
    for (const [name, r] of Object.entries(regs)) {
      let els = [...document.querySelectorAll(r.sel)];
      if (r.parent) els = els.slice(0, 1).map((e) => e.parentElement!).filter(Boolean);
      const boxes = els.map(rect);
      out[name] = r.all ? { box: boxes[0] ?? null, boxes } : { box: boxes[0] ?? null };
    }
    return out;
  }, regions as never) as never;
}

/** The soft keyboard, modelled: layout and visual viewport shrink to `height`, the screen keeps its size. */
async function keyboard(page: Page, w: number, screenH: number, height: number): Promise<void> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setDeviceMetricsOverride", {
    width: w,
    height,
    deviceScaleFactor: 1,
    mobile: true,
    screenWidth: w,
    screenHeight: screenH,
  });
  await expect.poll(() => page.evaluate(() => Math.round(window.visualViewport?.height ?? 0))).toBe(height);
  await page.waitForTimeout(500);
}

async function record(
  page: Page,
  info: TestInfo,
  surface: string,
  size: { width: number; height: number },
  regions: Record<string, Region>,
): Promise<void> {
  const sz = `${size.width}x${size.height}`;
  const rows: Row[] = [];
  const take = async (kbLabel: string): Promise<void> => {
    const m = await measure(page, regions);
    for (const [region, v] of Object.entries(m)) rows.push({ surface, size: sz, keyboard: kbLabel, region, box: v.box, ...(v.boxes ? { boxes: v.boxes } : {}) });
    if (kbLabel === "closed") {
      const missing = Object.entries(regions)
        .filter(([name, r]) => r.must && m[name].box === null)
        .map(([name]) => name);
      expect(missing, `${surface} ${sz}: always-present regions missing`).toEqual([]);
    }
  };
  await page.waitForTimeout(400);
  await take("closed");
  for (const h of KEYBOARDS) {
    await keyboard(page, size.width, size.height, h);
    await take(`vvh${h}`);
  }
  all.push(...rows);
  await info.attach(`phone-layout-${surface}-${sz}.json`, { body: JSON.stringify(rows, null, 2), contentType: "application/json" });
}

function table(rows: Row[]): string {
  const fmt = (b: Box | null) => (b ? `${b.x},${b.y} ${b.w}x${b.h}` : "null");
  const head = ["surface", "size", "keyboard", "region", "x,y w x h"];
  const body = rows.map((r) => [r.surface, r.size, r.keyboard, r.region, fmt(r.box) + (r.boxes && r.boxes.length > 1 ? `  (${r.boxes.length} rows: ${r.boxes.map((b) => b.h).join("/")})` : "")]);
  const widths = head.map((_, i) => Math.max(head[i].length, ...body.map((l) => l[i].length)));
  const line = (cells: string[]) => cells.map((c, i) => c.padEnd(widths[i])).join(" | ");
  return [line(head), widths.map((w) => "-".repeat(w)).join("-+-"), ...body.map(line)].map((l) => `PHUI0-PROBE ${l}`).join("\n");
}

async function openTerm(page: Page, size: { width: number; height: number }): Promise<void> {
  await page.setViewportSize(size);
  await installCloseWatcherStub(page);
  await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX, drive: true, viewer: "ws-e2eviewer01" });
  await mockView(page, 24);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator("[data-kb-term-viewport]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(".kb-drive")).toBeVisible();
}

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

/** PHUIHUB: the hub budget. The first row starts at or above y 156 (Spine 44, header 44, filters 44, gaps), the page
 *  pads at least 88 px at the bottom (the 56 px New session button plus two 16 px gaps), and the last row's More
 *  cell is never under that button. Taken keyboard closed, before `record` shrinks the viewport. */
async function hubBudget(page: Page, size: { width: number; height: number }): Promise<void> {
  const sz = `${size.width}x${size.height}`;
  const first = (await page.locator('[data-testid="hub-row"]').first().boundingBox())!;
  expect(first.y, `hub ${sz}: first row y`).toBeLessThanOrEqual(156);
  const pad = await page.locator(".kb-hub").evaluate((el) => parseFloat(getComputedStyle(el).paddingBottom));
  expect(pad, `hub ${sz}: bottom padding`).toBeGreaterThanOrEqual(88);
  // Scrolled to the end, whatever scrolls: the last row's More must be clear of the button.
  await page.evaluate(() => {
    const els = [document.scrollingElement, ...document.querySelectorAll(".body .view, .kb-hub, main")];
    for (const el of els) if (el) (el as HTMLElement).scrollTop = (el as HTMLElement).scrollHeight;
  });
  const more = (await page.locator('[data-testid="hub-live"] [data-testid="hub-actions-menu"]').last().boundingBox())!;
  const fab = (await page.locator('[data-testid="hub-new"]').boundingBox())!;
  const hit = more.x < fab.x + fab.width && fab.x < more.x + more.width && more.y < fab.y + fab.height && fab.y < more.y + more.height;
  expect(hit, `hub ${sz}: last row More ${JSON.stringify(more)} under New session ${JSON.stringify(fab)}`).toBe(false);
  await page.evaluate(() => {
    const els = [document.scrollingElement, ...document.querySelectorAll(".body .view, .kb-hub, main")];
    for (const el of els) if (el) (el as HTMLElement).scrollTop = 0;
  });
}

/**
 * PHUICONV: the Conversation view's budget, as assertions. The toolbar fits the phone with all four
 * chips pressed and the widest count a chip can show ("99+"), no control is clipped or overlaps its
 * neighbour, and the chrome (everything but the list) is at most 80 px, or 108 px with the working banner.
 */
async function assertConversationChrome(page: Page, sz: string): Promise<void> {
  for (const k of ["shell", "tools"]) {
    const chip = page.locator(`[data-testid="convview-kind-${k}"]`);
    if ((await chip.getAttribute("aria-pressed")) !== "true") await chip.click();
  }
  // The counts cap at "99+" (pinned in the DOM tests); stamp the widest face into every chip.
  await page.evaluate(() => {
    for (const el of document.querySelectorAll(".kb-convview__chip--kind .kb-convview__count")) el.setAttribute("data-count", "99+");
  });
  await page.waitForTimeout(100);
  const m = await page.evaluate(() => {
    const q = (sel: string) => document.querySelector(sel) as HTMLElement;
    const r = (e: Element) => {
      const b = e.getBoundingClientRect();
      return { l: b.left, r: b.right, t: b.top, b: b.bottom, w: b.width, h: b.height };
    };
    const bar = q('[data-testid="convview-bar"]');
    const controls = [
      q('[data-testid="convview-back"]'),
      ...Array.from(document.querySelectorAll(".kb-convview__chip--kind")),
      q('[data-testid="convview-find-open"]'),
      q('[data-testid="convview-raw-scrollback"]'),
    ].map((e) => ({ id: (e as HTMLElement).dataset.testid ?? "", ...r(e), clipped: e.scrollWidth > e.clientWidth + 1 }));
    const counts = Array.from(document.querySelectorAll(".kb-convview__chip--kind")).map((c) => {
      const cell = r(c);
      const inner = Array.from(c.children).map(r);
      return { cell, inner };
    });
    const view = r(q("[data-kb-convview]"));
    const scroll = r(q('[data-testid="convview-scroll"]'));
    return {
      bar: r(bar),
      barOverflow: bar.scrollWidth - bar.clientWidth,
      controls,
      counts,
      chrome: view.h - scroll.h,
      toolbar: r(bar).h,
      footer: r(q('[data-testid="convview-footer"]')).h,
      banner: document.querySelector('[data-testid="convview-banner"]') !== null,
    };
  });
  console.log(`PHUI0-PROBE conversation chrome ${sz} toolbar=${m.toolbar} footer=${m.footer} chrome=${m.chrome} banner=${m.banner}`);
  expect(m.barOverflow, `${sz}: the toolbar must not scroll`).toBeLessThanOrEqual(0);
  const sorted = [...m.controls].sort((a, b) => a.l - b.l);
  for (const c of sorted) {
    expect(c.l, `${sz} ${c.id} left`).toBeGreaterThanOrEqual(m.bar.l - 0.5);
    expect(c.r, `${sz} ${c.id} right`).toBeLessThanOrEqual(m.bar.r + 0.5);
    expect(c.h, `${sz} ${c.id} height`).toBeGreaterThanOrEqual(43.5);
  }
  for (let i = 1; i < sorted.length; i += 1) expect(sorted[i].l, `${sz} ${sorted[i].id} overlaps its neighbour`).toBeGreaterThanOrEqual(sorted[i - 1].r - 0.5);
  const chips = m.controls.filter((c) => c.id.startsWith("convview-kind-"));
  expect(chips).toHaveLength(4);
  for (const c of chips) {
    expect(c.w, `${sz} ${c.id} width`).toBeGreaterThanOrEqual(47.5);
    expect(c.clipped, `${sz} ${c.id} clipped`).toBe(false);
  }
  for (const { cell, inner } of m.counts) for (const e of inner) expect(e.l >= cell.l - 0.5 && e.r <= cell.r + 0.5 && e.t >= cell.t - 0.5 && e.b <= cell.b + 0.5, `${sz} chip content inside its cell`).toBe(true);
  expect(m.toolbar, `${sz} toolbar height`).toBeLessThanOrEqual(44.5);
  expect(m.chrome, `${sz} chrome (everything but the list)`).toBeLessThanOrEqual(m.banner ? 108 : 80);
}

test.describe.configure({ mode: "serial" });

test.describe("PHUI0 phone layout probe", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 760 } });
  test.beforeAll(() => {
    all.length = 0;
  });

  for (const size of SIZES) {
    const sz = `${size.width}x${size.height}`;

    test(`phone terminal ${sz}`, async ({ page }, info) => {
      await openTerm(page, size);
      await record(page, info, "terminal", size, TERM_REGIONS);
    });

    test(`conversation view ${sz}`, async ({ page }, info) => {
      await openTerm(page, size);
      const w = (await page.locator(WATCH).boundingBox())!;
      await touchDrag(page, Math.round(w.x + 40), Math.round(w.y + 20), Math.round(w.y + 320));
      await expect(page.locator("[data-kb-convview]")).toBeVisible();
      await page.waitForTimeout(400);
      await assertConversationChrome(page, sz);
      await record(page, info, "conversation", size, CONV_REGIONS);
    });

    test(`terminals hub ${sz}`, async ({ page }, info) => {
      await page.setViewportSize(size);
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
      await page.goto(`${BASE}/terminals`);
      await expect(page.locator('[data-testid="hub-row"]').first()).toBeVisible({ timeout: 20_000 });
      await hubBudget(page, size);
      await record(page, info, "hub", size, HUB_REGIONS);
    });
  }

  test("report: the measured table", async ({}, info) => {
    expect(all.length).toBeGreaterThan(0);
    await info.attach("phone-layout.json", { body: JSON.stringify(all, null, 2), contentType: "application/json" });
    console.log(table(all));
  });
});
