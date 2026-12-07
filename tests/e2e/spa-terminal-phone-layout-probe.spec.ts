import { test, expect, type Page, type TestInfo } from "@playwright/test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { touchDrag } from "./fixtures/touch-drag";
import { BOX, mockView } from "./fixtures/conv-view-mock";

// PHUI0 - the phone layout PROBE. Every region is measured with getBoundingClientRect at three
// phone sizes, keyboard closed and with the layout and visual viewport shrunk to 480 and 440 px
// (CDP Emulation.setDeviceMetricsOverride, the CVTYPE keyboard model; real Android keyboards are
// only approximated). A region that must always exist being missing fails. Output: one JSON
// attachment per case, the aggregate `phone-layout.json`, and one aligned `PHUI0-PROBE` table in
// the log.
//
// PHUI-TERM turns the TERMINAL rows into assertions against the paper's budget (the conversation
// and hub rows are measured exactly as before and still assert nothing about sizes). Chrome is the
// sheet's height minus the Watch pane's: idle (composer mode, replies shown) at most 215, busy
// (choice bar, guard line, attachment chip) at most 320, and with the soft keyboard up (vvh 480
// and 440) direct typing at most 115 and the composer at most 165. BEFORE (PHUI0, direct mode,
// 390x760): top chrome 153 (handle 20 + header bar 53 + extra row 53 + status row 26), dock 153
// closed and 105 with the keyboard up.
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
  // PHUI-TERM: the two rows that stood here (extra row, status row) were folded into the title bar; these
  // are its own parts (null is allowed).
  "name block": { sel: ".kb-term-phone__nameblock" },
  "context bar": { sel: ".kb-term-phone__ctx" },
  watch: { sel: WATCH, must: true },
  "guard row": { sel: ".kb-drive__caption" },
  dock: { sel: ".kb-drive", must: true },
  "dock head": { sel: ".kb-drive__head" },
  keybar: { sel: ".kb-drive__keybar", must: true },
  "quick replies": { sel: ".kb-drive__replies" },
  composer: { sel: ".kb-drive__composer" },
  "composer rows": { sel: ".kb-drive__composer-line", all: true },
};
/** PHUI-TERM: what the terminal tests measure beyond the shared rows (the conversation and hub tables are untouched). */
const TERM_ONLY: Record<string, Region> = {
  sheet: { sel: ".kb-sheet", must: true },
  "choice bar": { sel: ".kb-drive__choice" },
  attachment: { sel: ".kb-drive__attached" },
  "title buttons": { sel: ".kb-term-phone__bar button", all: true },
};
const TERM_PROBE: Record<string, Region> = { ...TERM_REGIONS, ...TERM_ONLY };
const CONV_REGIONS: Record<string, Region> = {
  ...TERM_REGIONS,
  "conv view": { sel: "[data-kb-convview]", must: true },
  "conv toolbar": { sel: '[data-testid="convview-bar"]', must: true },
  "conv chips": { sel: ".kb-convview__chips" },
  "conv scroll": { sel: '[data-testid="convview-scroll"]', must: true },
  "conv latest row": { sel: '[data-testid="convview-latest"]' },
  "conv footer": { sel: '[data-testid="convview-footer"]' },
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
  /** Runs once after the keyboard-closed reading, before the keyboard states (focus the field the keyboard is "for"). */
  beforeKeyboard?: () => Promise<void>,
): Promise<Row[]> {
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
  if (beforeKeyboard) await beforeKeyboard();
  for (const h of KEYBOARDS) {
    await keyboard(page, size.width, size.height, h);
    await take(`vvh${h}`);
  }
  all.push(...rows);
  await info.attach(`phone-layout-${surface}-${sz}.json`, { body: JSON.stringify(rows, null, 2), contentType: "application/json" });
  return rows;
}

/** The sheet's height minus the Watch pane's: everything the terminal panel spends on chrome. */
function chromeOf(rows: Row[], keyboard: string): number {
  const at = (region: string): Box => rows.find((r) => r.keyboard === keyboard && r.region === region)!.box!;
  return Math.round((at("sheet").h - at("watch").h) * 10) / 10;
}

/** The terminal budget (PHUI-TERM), asserted for every keyboard state named. */
function assertCaps(rows: Row[], sz: string, caps: Record<string, number>): void {
  for (const [keyboard, cap] of Object.entries(caps)) {
    const chrome = chromeOf(rows, keyboard);
    console.log(`PHUI-TERM-CHROME ${rows[0].surface} ${sz} ${keyboard} chrome=${chrome} cap=${cap}`);
    expect(chrome, `${rows[0].surface} ${sz} ${keyboard}: chrome ${chrome} over the cap ${cap}`).toBeLessThanOrEqual(cap);
  }
}

function table(rows: Row[]): string {
  const fmt = (b: Box | null) => (b ? `${b.x},${b.y} ${b.w}x${b.h}` : "null");
  const head = ["surface", "size", "keyboard", "region", "x,y w x h"];
  const body = rows.map((r) => [r.surface, r.size, r.keyboard, r.region, fmt(r.box) + (r.boxes && r.boxes.length > 1 ? `  (${r.boxes.length} rows: ${r.boxes.map((b) => b.h).join("/")})` : "")]);
  const widths = head.map((_, i) => Math.max(head[i].length, ...body.map((l) => l[i].length)));
  const line = (cells: string[]) => cells.map((c, i) => c.padEnd(widths[i])).join(" | ");
  return [line(head), widths.map((w) => "-".repeat(w)).join("-+-"), ...body.map(line)].map((l) => `PHUI0-PROBE ${l}`).join("\n");
}

type FakeStats = { setBlocked(on: boolean, tool?: string): void };

async function openTerm(page: Page, size: { width: number; height: number }, o: { blocked?: boolean } = {}): Promise<FakeStats> {
  await page.setViewportSize(size);
  await installCloseWatcherStub(page);
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX, drive: true, viewer: "ws-e2eviewer01" })) as FakeStats;
  // The live-status poll runs every 10 s: a block set before the page loads is there on the first read.
  if (o.blocked) stats.setBlocked(true, "Bash");
  await mockView(page, 24);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator("[data-kb-term-viewport]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(".kb-drive")).toBeVisible();
  return stats;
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

test.describe.configure({ mode: "serial" });

test.describe("PHUI0 phone layout probe", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 760 } });
  test.beforeAll(() => {
    all.length = 0;
  });

  for (const size of SIZES) {
    const sz = `${size.width}x${size.height}`;

    // Direct typing (the default): the PHUI0 baseline state, now with the budget asserted.
    test(`phone terminal ${sz}`, async ({ page }, info) => {
      await openTerm(page, size);
      const rows = await record(page, info, "terminal", size, TERM_PROBE, async () => {
        // The soft keyboard is "for" the proxy: tap the grid so the keyboard signal reads open.
        const w = (await page.locator(WATCH).boundingBox())!;
        await page.touchscreen.tap(Math.round(w.x + 40), Math.round(w.y + 40));
        await expect(page.locator("[data-kb-term-input]")).toBeFocused();
      });
      assertCaps(rows, sz, { vvh480: 115, vvh440: 115 });
      const closed = (name: string): Box => rows.find((r) => r.keyboard === "closed" && r.region === name)!.box!;
      // One 45 px title bar under a 12 px handle strip; the dock is the key bar alone.
      expect(closed("header bar").h).toBe(45);
      expect(closed("sheet handle").h).toBe(12);
      expect(closed("name block").w, "the name block keeps at least 120 px").toBeGreaterThanOrEqual(120);
      expect(rows.find((r) => r.region === "dock head")!.box, "no dock head row").toBeNull();
      expect(rows.find((r) => r.region === "quick replies" && r.keyboard === "closed")!.box, "no replies in direct typing").toBeNull();
      const buttons = rows.find((r) => r.keyboard === "closed" && r.region === "title buttons")!.boxes!;
      for (const b of buttons) expect(b.h, "every title button is 44 px tall").toBe(44);
    });

    // Idle, composer mode, quick replies shown: at most 215. With the keyboard up and nothing pending the
    // replies give way: at most 165.
    test(`phone terminal composer idle ${sz}`, async ({ page }, info) => {
      await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "0"));
      await openTerm(page, size);
      await expect(page.locator(".kb-drive__replies")).toBeVisible();
      await expect(page.locator(".kb-drive__composer-line")).toBeVisible();
      const rows = await record(page, info, "terminal-composer", size, TERM_PROBE, async () => {
        await page.locator('[data-testid="kb-drive-input"]').focus();
      });
      assertCaps(rows, sz, { closed: 215, vvh480: 165, vvh440: 165 });
      const closed = (name: string): Box | null => rows.find((r) => r.keyboard === "closed" && r.region === name)!.box;
      expect(closed("quick replies")!.h).toBe(44);
      expect(closed("keybar")!.h).toBeGreaterThanOrEqual(48);
      expect(closed("name block")!.w, "the name block keeps at least 120 px").toBeGreaterThanOrEqual(120);
      expect(rows.find((r) => r.keyboard === "vvh480" && r.region === "quick replies")!.box, "replies give way to the keyboard").toBeNull();
    });

    // Busy: the choice bar (52), a guard line (20) and an attachment chip (44) on top of idle: at most 320.
    test(`phone terminal busy ${sz}`, async ({ page }, info) => {
      await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "0"));
      await openTerm(page, size, { blocked: true });
      await expect(page.locator(".kb-drive__choice")).toBeVisible({ timeout: 25_000 });
      // A guard line: a tapped Ctrl-C says to hold it.
      await page.locator('[data-testid="kb-drive-key-C-c"]').click();
      await expect(page.locator(".kb-drive__caption")).toBeVisible();
      // An attachment chip: a synthetic picture through the composer's file input.
      const png = Buffer.alloc(72, 0x5a);
      Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(png, 0);
      await page.setInputFiles('[data-testid="kb-drive-file"]', { name: "p.png", mimeType: "image/png", buffer: png });
      await expect(page.locator(".kb-drive__attached")).toBeVisible();
      const rows = await record(page, info, "terminal-busy", size, TERM_PROBE);
      assertCaps(rows, sz, { closed: 320 });
      const closed = (name: string): Box => rows.find((r) => r.keyboard === "closed" && r.region === name)!.box!;
      expect(closed("choice bar").h).toBe(52);
      expect(closed("guard row").h).toBeLessThanOrEqual(22);
    });

    test(`conversation view ${sz}`, async ({ page }, info) => {
      await openTerm(page, size);
      const w = (await page.locator(WATCH).boundingBox())!;
      await touchDrag(page, Math.round(w.x + 40), Math.round(w.y + 20), Math.round(w.y + 320));
      await expect(page.locator("[data-kb-convview]")).toBeVisible();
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
      await record(page, info, "hub", size, HUB_REGIONS);
    });
  }

  test("report: the measured table", async ({}, info) => {
    expect(all.length).toBeGreaterThan(0);
    await info.attach("phone-layout.json", { body: JSON.stringify(all, null, 2), contentType: "application/json" });
    console.log(table(all));
  });
});
