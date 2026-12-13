import { test, expect, type APIRequestContext } from "@playwright/test";
import { BASE } from "./helpers";

// GLANCE4 - the /sessions Now band's By folder view uses the height it has. Eight live sessions in four folders
// (one blocked) must all be visible at 1440x900 with the band itself not scrolling; on a phone every target in
// the band is at least 44 px. Named `zzz-` like the other glance specs: it adds live sessions, so every
// assertion is scoped to this spec's own folders.
const STAMP = Date.now();
const DIRS = ["a", "b", "c", "d"].map((d) => `e2e-density-${d}-${STAMP}`);
const SESSIONS = DIRS.flatMap((dir, i) => [0, 1].map((n) => ({ sid: `e2e-density-${i}${n}-${STAMP}`, dir })));
const BLOCKED = SESSIONS[0];

async function beat(request: APIRequestContext, sid: string, dir: string, event: string, detail?: object) {
  // `tool` beats carry a tool name so the row has a real summary slot.
  const r = await request.post(`${BASE}/api/sessions/beat`, {
    data: {
      v: 1,
      session_id: sid,
      harness: "claude",
      event,
      at: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
      cwd: `/work/${dir}`,
      ...(detail ? { detail } : {}),
    },
  });
  expect(r.status(), `beat ${event}`).toBe(200);
}

test.describe("Now band density", () => {
  test.afterAll(async ({ request }) => {
    for (const s of SESSIONS) await beat(request, s.sid, s.dir, "end");
  });

  test.beforeAll(async ({ request }) => {
    for (const s of SESSIONS) await beat(request, s.sid, s.dir, "start");
    // A real summary on every non-blocked row, so the height bound covers a row with its summary slot.
    for (const s of SESSIONS.slice(1)) await beat(request, s.sid, s.dir, "tool", { tool: "Bash", phase: "start" });
    await beat(request, BLOCKED.sid, BLOCKED.dir, "blocked", {
      reason: "Claude needs your permission to use Bash",
      tool: "Bash",
    });
  });

  test("1440x900: every folder and row is visible without scrolling the band", async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`${BASE}/sessions`);
    const band = page.getByTestId("sessions-now-band");
    await expect(band).toBeVisible();
    for (const dir of DIRS) {
      await expect(page.locator(`[data-testid="nowf-group"][data-folder="${dir}"]`)).toBeVisible();
    }
    const m = await page.evaluate((dirs) => {
      const bandEl = document.querySelector('[data-testid="sessions-now-band"]') as HTMLElement;
      const b = bandEl.getBoundingClientRect();
      const vh = window.innerHeight;
      const vw = window.innerWidth;
      const inside = (el: Element) => {
        const r = el.getBoundingClientRect();
        return r.top >= b.top - 1 && r.bottom <= b.bottom + 1 && r.top >= 0 && r.bottom <= vh && r.left >= 0 && r.right <= vw;
      };
      const groups = dirs.map((d) => document.querySelector(`[data-testid="nowf-group"][data-folder="${d}"]`)!);
      const heads = groups.map((g) => inside(g.querySelector("h3")!));
      const rows = groups.flatMap((g) => [...g.querySelectorAll('[data-testid="nowf-row"]')].map(inside));
      const rowHeights = groups.flatMap((g) =>
        [...g.querySelectorAll('[data-testid="nowf-row"]:not([data-blocked])')].map((r) => r.getBoundingClientRect().height),
      );
      const columns = new Set(groups.map((g) => Math.round(g.getBoundingClientRect().left))).size;
      return {
        foreign: document.querySelectorAll('[data-testid="nowf-group"]').length - dirs.length,
        heads,
        rows,
        rowHeights,
        columns,
        scrollHeight: bandEl.scrollHeight,
        clientHeight: bandEl.clientHeight,
      };
    }, DIRS);
    expect(m.heads).toEqual([true, true, true, true]);
    expect(m.rows).toHaveLength(8);
    expect(m.rows.every(Boolean)).toBe(true);
    // Other zzz specs may leave live sessions of their own in the band: the whole-band no-scroll claim only
    // holds when ours are the only groups; the per-element containment above holds either way.
    if (m.foreign === 0) expect(m.scrollHeight).toBeLessThanOrEqual(m.clientHeight + 1);
    expect(m.columns).toBeGreaterThan(1);
    for (const h of m.rowHeights) expect(h).toBeLessThan(48);
    // The blocked row still carries its request, on a second line.
    const blocked = page.locator(`[data-testid="nowf-group"][data-folder="${BLOCKED.dir}"] [data-blocked]`);
    await expect(blocked.getByTestId("nowf-request-text")).toHaveText("Claude needs your permission to use Bash");
    // The counts bar is part of the band's top.
    await expect(page.getByTestId("now-summary")).toBeVisible();
  });

  test("1440x900: the counts bar stays at the band top while the band scrolls", async ({ page, request }) => {
    const extra = Array.from({ length: 14 }, (_, i) => ({ sid: `e2e-density-x${i}-${STAMP}`, dir: `e2e-density-x${i}-${STAMP}` }));
    try {
      for (const s of extra) await beat(request, s.sid, s.dir, "start");
      await page.setViewportSize({ width: 1440, height: 700 });
      await page.goto(`${BASE}/sessions`);
      const band = page.getByTestId("sessions-now-band");
      await expect(band).toBeVisible();
      await expect(page.locator(`[data-testid="nowf-group"][data-folder="${extra[13].dir}"]`)).toBeAttached();
      const m = await page.evaluate(() => {
        const b = document.querySelector('[data-testid="sessions-now-band"]') as HTMLElement;
        const before = (document.querySelector('[data-testid="now-summary"]') as HTMLElement).getBoundingClientRect().top - b.getBoundingClientRect().top;
        b.scrollTop = b.scrollHeight;
        const after = (document.querySelector('[data-testid="now-summary"]') as HTMLElement).getBoundingClientRect().top - b.getBoundingClientRect().top;
        return { scrolled: b.scrollTop, overflow: b.scrollHeight > b.clientHeight, before, after };
      });
      expect(m.overflow).toBe(true);
      expect(m.scrolled).toBeGreaterThan(0);
      expect(Math.abs(m.after - m.before)).toBeLessThanOrEqual(2);
    } finally {
      for (const s of extra) await beat(request, s.sid, s.dir, "end");
    }
  });

  test("390x844: every target in the band is at least 44px high", async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true });
    const page = await ctx.newPage();
    try {
      await page.goto(`${BASE}/sessions`);
      const band = page.getByTestId("sessions-now-band");
      await expect(band).toBeVisible();
      await expect(page.locator(`[data-testid="nowf-group"][data-folder="${DIRS[0]}"]`)).toBeVisible();
      const heights = await page.evaluate((dirs) => {
        const out: { what: string; h: number }[] = [];
        for (const d of dirs) {
          const g = document.querySelector(`[data-testid="nowf-group"][data-folder="${d}"]`)!;
          for (const el of g.querySelectorAll("a, button")) {
            const r = (el as HTMLElement).getBoundingClientRect();
            if (r.width > 0 && r.height > 0) out.push({ what: (el.textContent ?? "").trim(), h: r.height });
          }
        }
        return out;
      }, DIRS);
      expect(heights.length).toBeGreaterThan(0);
      for (const t of heights) expect(t.h, t.what).toBeGreaterThanOrEqual(43.5);
    } finally {
      await ctx.close();
    }
  });
});
