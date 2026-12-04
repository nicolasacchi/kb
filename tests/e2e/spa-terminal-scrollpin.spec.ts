import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// SCROLLPIN - the terminal route never scrolls the page; a wheel (desktop) or a one-finger drag
// (phone) over the terminal column scrolls the terminal's scrollback only. On desktop there is no
// separate input widget (keys go to xterm), so "the input area stays put" is the panel's bar and
// view boxes; the pinned input area is the phone dock. CHROMIUM only; transport is the fake tap.

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

const VIEW = "[data-kb-term]";
const VP = "[data-kb-term-viewport]";

async function pageScroll(page: Page): Promise<{ doc: number; view: number; docOver: boolean; viewOver: boolean }> {
  return page.evaluate(() => {
    const doc = document.scrollingElement as HTMLElement;
    const view = document.querySelector<HTMLElement>(".view");
    return {
      doc: doc.scrollTop,
      view: view?.scrollTop ?? 0,
      docOver: doc.scrollHeight > doc.clientHeight,
      viewOver: view ? view.scrollHeight > view.clientHeight : false,
    };
  });
}

async function viewportY(page: Page): Promise<number> {
  return page.evaluate(() => {
    const host = document.querySelector("[data-kb-term]") as unknown as { __kbTerm: { buffer: { active: { viewportY: number } } } };
    return host.__kbTerm.buffer.active.viewportY;
  });
}

test.describe("SCROLLPIN desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("a wheel over the chrome scrolls the scrollback, the page and the panel never move", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 200 });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator(VIEW)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    const bar = page.locator('[data-testid="kb-term-bar"]');
    const panel = page.locator('[data-testid="kb-terminal"]');
    await expect(bar).toBeVisible();

    // The page is pinned: nothing overflows the document or the routed view.
    const before = await pageScroll(page);
    expect(before.docOver).toBe(false);
    expect(before.viewOver).toBe(false);
    const barBox = (await bar.boundingBox())!;
    const panelBox = (await panel.boundingBox())!;
    const startY = await viewportY(page);
    expect(startY).toBeGreaterThan(0);

    // 1. over the title bar
    await page.mouse.move(barBox.x + barBox.width / 2, barBox.y + barBox.height / 2);
    await page.mouse.wheel(0, -300);
    await expect.poll(() => viewportY(page)).toBeLessThan(startY);
    const afterBar = await viewportY(page);

    // 2. over the panel's own padding beside the view
    await page.mouse.move(panelBox.x + 2, panelBox.y + panelBox.height / 2);
    await page.mouse.wheel(0, -300);
    await expect.poll(() => viewportY(page)).toBeLessThan(afterBar);

    // 3. over xterm itself (xterm's own handler)
    const vb = (await page.locator(VIEW).boundingBox())!;
    const afterGap = await viewportY(page);
    await page.mouse.move(vb.x + 40, vb.y + 40);
    await page.mouse.wheel(0, 150);
    await expect.poll(() => viewportY(page)).toBeGreaterThan(afterGap);

    const after = await pageScroll(page);
    expect(after.doc).toBe(0);
    expect(after.view).toBe(0);
    expect(await bar.boundingBox()).toEqual(barBox);
    expect(await panel.boundingBox()).toEqual(panelBox);
  });

  test("a rail list with its own overflow scrolls alone: not the page, not the terminal", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 200 });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator(VIEW)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await expect(page.locator('[data-testid="term-rail-toggle"]')).toHaveAttribute("aria-expanded", "true");
    await page.evaluate(() => {
      const panel = document.querySelector(".kb-termshell__panel") ?? document.querySelector(".kb-termshell__rail")!;
      const probe = document.createElement("div");
      probe.id = "scrollpin-probe";
      probe.style.cssText = "overflow:auto;height:80px";
      probe.innerHTML = '<div style="height:900px">tall</div>';
      panel.prepend(probe);
    });
    const probe = page.locator("#scrollpin-probe");
    const pb = (await probe.boundingBox())!;
    const y0 = await viewportY(page);
    await page.mouse.move(pb.x + pb.width / 2, pb.y + pb.height / 2);
    await page.mouse.wheel(0, 200);
    await expect.poll(() => probe.evaluate((e) => e.scrollTop)).toBeGreaterThan(0);
    expect(await viewportY(page)).toBe(y0);
    const s = await pageScroll(page);
    expect(s.doc).toBe(0);
    expect(s.view).toBe(0);
  });

  test("leaving the terminal route releases the pin", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 200 });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator(VIEW)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await expect(page.locator("html")).toHaveAttribute("data-kb-scrollpin", "1");
    await page.locator('[data-testid="kb-term-close"]').click();
    await expect(page.locator("html")).not.toHaveAttribute("data-kb-scrollpin", "1");
    await expect(page.locator(".view[data-kb-scrollpin]")).toHaveCount(0);
  });
});

test.describe("SCROLLPIN phone 390x844", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  async function drag(page: Page, x: number, y0: number, y1: number): Promise<void> {
    const cdp = await page.context().newCDPSession(page);
    const pt = (y: number) => [{ x, y, id: 1 }];
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: pt(y0) });
    const steps = 12;
    for (let i = 1; i <= steps; i += 1) {
      await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: pt(y0 + ((y1 - y0) * i) / steps) });
      await page.waitForTimeout(16);
    }
    await page.waitForTimeout(150);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await cdp.detach();
  }

  test("a drag on the chrome moves neither the page nor the dock; a drag on the terminal scrolls it", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 200, drive: true, viewer: "ws-e2eviewer01" });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    const vp = page.locator(VP);
    await expect(vp).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    const bar = page.locator(".kb-term-phone__bar");
    const dock = page.locator(".kb-drive");
    await expect(bar).toBeVisible();
    await expect(dock).toBeVisible();
    const barBox = (await bar.boundingBox())!;
    const dockBox = (await dock.boundingBox())!;
    const vy0 = Number(await vp.getAttribute("data-kb-term-vy"));

    // chrome: down on the bar, up on the dock (a sideways-free spot at its left edge)
    await drag(page, barBox.x + 4, barBox.y + 4, barBox.y + 160);
    await drag(page, dockBox.x + 2, dockBox.y + 6, dockBox.y - 120);
    expect((await pageScroll(page)).doc).toBe(0);
    expect(await bar.boundingBox()).toEqual(barBox);
    expect(await dock.boundingBox()).toEqual(dockBox);

    // the terminal: a one-finger drag down scrolls the scrollback up
    // The Watch area is bottom-anchored: aim inside the part that is visible.
    const vb = (await page.locator(".kb-term-phone__watch").boundingBox())!;
    await drag(page, Math.round(vb.x + 40), Math.round(vb.y + 20), Math.round(vb.y + 20 + 200));
    await expect.poll(async () => Number(await vp.getAttribute("data-kb-term-vy"))).toBeLessThan(vy0);
    expect((await pageScroll(page)).doc).toBe(0);
    expect(await dock.boundingBox()).toEqual(dockBox);
  });
});
