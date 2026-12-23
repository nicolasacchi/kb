import { test, expect, type BrowserContext, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { ARTIFACT } from "./fixtures/phone2-fixtures";
import { installIdentity, withBanners } from "./fixtures/desk-fixtures";

// DKSHELLB - with both banners showing on desktop, the document still fits the viewport, the first content
// row starts below the banners, and the two banners do not overlap. Chromium only, fine pointer.

const SIZES = [
  { width: 1280, height: 800 },
  { width: 1920, height: 1080 },
];

test.beforeEach(async ({ browserName, page }) => {
  test.skip(browserName !== "chromium", "desktop notices are Chromium only");
  await page.clock.install();
});

/**
 * Await `work` while the page's clock jumps a second at a time. The banners wait on page timers only (the
 * new-build settle reads, the daemon-down grace, the stream's reconnect backoff; `?sse=direct` keeps the stream
 * in this tab), so every timer still has to fire, in order, but nobody sits it out.
 */
async function withFastTimers<T>(page: Page, work: Promise<T>): Promise<T> {
  let settled = false;
  const mark = () => {
    settled = true;
  };
  void work.then(mark, mark);
  while (!settled) await page.clock.fastForward(1_000);
  return work;
}

async function showBanners(page: Page, context: BrowserContext, ident: Parameters<typeof withBanners>[2]): Promise<void> {
  // The daemon-down banner only shows on a page that has been connected once.
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as { __KB_SSE__?: { status(): { daemons: { phase: string }[] } } }).__KB_SSE__?.status().daemons[0]?.phase ??
          "disconnected",
      ),
    )
    .not.toBe("disconnected");
  await withFastTimers(page, withBanners(page, context, ident));
}

type Box = { top: number; bottom: number };

async function measure(page: Page): Promise<{ fit: [number, number]; body: number; banners: Box[]; h: string }> {
  return page.evaluate(() => {
    const boxes = [...document.querySelectorAll(".kb-daemon-down, .kb-newbuild")]
      .map((e) => e.getBoundingClientRect())
      .filter((b) => b.height > 0)
      .map((b) => ({ top: b.top, bottom: b.bottom }));
    const body = document.querySelector(".app > .body")?.getBoundingClientRect().top ?? 0;
    return {
      fit: [document.documentElement.scrollHeight, window.innerHeight] as [number, number],
      body,
      banners: boxes,
      h: getComputedStyle(document.documentElement).getPropertyValue("--notices-h").trim(),
    };
  });
}

async function check(page: Page, expectFixedBodyBelow: boolean): Promise<void> {
  const m = await measure(page);
  expect(m.banners.length, "both banners are visible").toBe(2);
  expect(m.fit[0], `scrollHeight ${m.fit[0]} <= innerHeight ${m.fit[1]}`).toBeLessThanOrEqual(m.fit[1]);
  const [a, b] = [...m.banners].sort((x, y) => x.top - y.top);
  expect(b.top, "banners do not overlap").toBeGreaterThanOrEqual(a.bottom - 0.5);
  if (expectFixedBodyBelow) {
    expect(m.body, "the body starts below the banners").toBeGreaterThanOrEqual(b.bottom - 1);
    expect(parseFloat(m.h)).toBeGreaterThan(0);
  }
}

for (const size of SIZES) {
  test.describe(`${size.width}x${size.height}`, () => {
    test.use({ viewport: size, hasTouch: false });

    test("gallery", async ({ page, context }) => {
      const ident = await installIdentity(page);
      await page.goto(`${BASE}/?kb=canon&sse=direct`);
      await page.locator(".kb-head").waitFor({ state: "visible", timeout: 30_000 });
      await showBanners(page, context, ident);
      await check(page, true);
      await context.setOffline(false);
    });

    test("reader", async ({ page, context }) => {
      const ident = await installIdentity(page);
      await page.goto(`${BASE}${ARTIFACT}?sse=direct`);
      await page.locator(".kb-ctxbar").waitFor({ state: "visible", timeout: 30_000 });
      await showBanners(page, context, ident);
      await check(page, true);
      await context.setOffline(false);
    });

    test("terminal page", async ({ page, context }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      const ident = await installIdentity(page, { terminal_admitted: true });
      await page.goto(`${BASE}/terminals/${TERM_ID}?sse=direct`);
      await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
      await showBanners(page, context, ident);
      // The newer-version notice sits in the shell's own slot here (in flow), so only the daemon row is fixed.
      const m = await measure(page);
      expect(m.fit[0], `scrollHeight ${m.fit[0]} <= innerHeight ${m.fit[1]}`).toBeLessThanOrEqual(m.fit[1]);
      await context.setOffline(false);
    });

    test("a dismissed notice shrinks --notices-h and recovery clears it", async ({ page, context }) => {
      const ident = await installIdentity(page);
      await page.goto(`${BASE}/?kb=canon&sse=direct`);
      await page.locator(".kb-head").waitFor({ state: "visible", timeout: 30_000 });
      await showBanners(page, context, ident);
      const both = parseFloat((await measure(page)).h);
      await page.locator('[data-testid="new-build-dismiss"]').click();
      const one = parseFloat((await measure(page)).h);
      expect(one).toBeGreaterThan(0);
      expect(one).toBeLessThan(both);
      await context.setOffline(false);
      await withFastTimers(page, expect(page.locator(".kb-daemon-down")).toHaveCount(0, { timeout: 20_000 }));
      await expect.poll(async () => (await measure(page)).h).toMatch(/^(0px|)$/);
    });
  });
}
