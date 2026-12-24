import { test, expect, type APIRequestContext } from "@playwright/test";
import { BASE } from "./helpers";

// GLANCE5 - on a phone the /sessions Now band is not a nested scroller: eight live sessions in four folders
// (one blocked) are all reachable by scrolling the PAGE, only the folder that needs you is open, and every
// group head is a 44 px target. Named `zzz-` like the other glance specs: it adds live sessions, so every
// assertion is scoped to this spec's own folders.
const STAMP = Date.now();
const DIRS = ["a", "b", "c", "d"].map((d) => `e2e-phone-${d}-${STAMP}`);
const SESSIONS = DIRS.flatMap((dir, i) => [0, 1].map((n) => ({ sid: `e2e-phone-${i}${n}-${STAMP}`, dir })));
const BLOCKED = SESSIONS[0];

async function beat(request: APIRequestContext, sid: string, dir: string, event: string, detail?: object) {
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

test.describe("Now band on a phone", () => {
  test.afterAll(async ({ request }) => {
    for (const s of SESSIONS) await beat(request, s.sid, s.dir, "end");
  });

  test.beforeAll(async ({ request }) => {
    for (const s of SESSIONS) await beat(request, s.sid, s.dir, "start");
    await beat(request, BLOCKED.sid, BLOCKED.dir, "blocked", {
      reason: "Claude needs your permission to use Bash",
      tool: "Bash",
    });
  });

  test("390x844: the band does not scroll on its own and every folder head is reachable by scrolling the page", async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true });
    const page = await ctx.newPage();
    try {
      await page.goto(`${BASE}/sessions`);
      await expect(page.getByTestId("sessions-now-band")).toBeVisible();
      for (const dir of DIRS) {
        await expect(page.locator(`[data-testid="nowf-group"][data-folder="${dir}"]`)).toBeAttached();
      }
      const own = await page.evaluate(() => {
        const band = document.querySelector('[data-testid="sessions-now-band"]') as HTMLElement;
        const oy = getComputedStyle(band).overflowY;
        // The nearest ancestor that actually scrolls is the page's scroller.
        let a: HTMLElement | null = band.parentElement;
        while (a && !(a.scrollHeight > a.clientHeight + 1 && /(auto|scroll)/.test(getComputedStyle(a).overflowY))) {
          a = a.parentElement;
        }
        const root = document.scrollingElement as HTMLElement;
        return {
          oy,
          scrollHeight: band.scrollHeight,
          clientHeight: band.clientHeight,
          pageScrolls: !!a || root.scrollHeight > window.innerHeight + 1,
          hOverflow: root.scrollWidth > root.clientWidth + 1,
        };
      });
      expect(own.oy).not.toMatch(/auto|scroll/);
      expect(own.scrollHeight).toBeLessThanOrEqual(own.clientHeight + 1);
      expect(own.pageScrolls).toBe(true);
      expect(own.hOverflow).toBe(false);

      for (const dir of DIRS) {
        const toggle = page.locator(`[data-testid="nowf-group"][data-folder="${dir}"] [data-testid="nowf-group-toggle"]`);
        // Centre the head between the Spine and the tab bar. scrollIntoViewIfNeeded would leave a head that is
        // inside the 844 px viewport but under the fixed tab bar where it is, which a user cannot tap.
        await toggle.evaluate((el) => el.scrollIntoView({ block: "center" }));
        const box = await toggle.boundingBox();
        expect(box, dir).not.toBeNull();
        // Not under the fixed Spine at the top, nor the tab bar at the bottom.
        const chrome = await page.evaluate(() => ({
          spineBottom: document.querySelector(".kb-head")?.getBoundingClientRect().bottom ?? 0,
          tabTop: document.querySelector(".kb-tabbar")?.getBoundingClientRect().top ?? 844,
        }));
        expect(box!.y, dir).toBeGreaterThanOrEqual(chrome.spineBottom - 0.5);
        expect(box!.y + box!.height, dir).toBeLessThanOrEqual(chrome.tabTop + 0.5);
        expect(box!.height, dir).toBeGreaterThanOrEqual(43.5);
        const open = await toggle.getAttribute("aria-expanded");
        expect(open, dir).toBe(dir === BLOCKED.dir ? "true" : "false");
      }
      const need = page.locator(`[data-testid="nowf-group"][data-folder="${BLOCKED.dir}"] [data-testid="nowf-group-needyou"]`);
      await expect(need).toHaveText("1 needs you");
      await expect(page.locator(`[data-testid="nowf-group"][data-folder="${DIRS[1]}"] [data-testid="nowf-group-needyou"]`)).toHaveCount(0);
    } finally {
      await ctx.close();
    }
  });
});
