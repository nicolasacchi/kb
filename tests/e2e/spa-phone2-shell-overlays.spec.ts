import { test, expect, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { SIZES, keyboard, measure, noHorizontalOverflow, sweepTargets } from "./fixtures/phone2-probe";

// PH2SHELLB - PHUI2 SHELL-B: the phone overlays. Cmdk is a full-height Back-closable page; the two
// banners are one 44 px row that pushes the body down; a toast clears the tab bar; the confirm prompt
// is a slim sheet. Nothing is measured against a number the tab bar owns: the live `.kb-tabbar` box is
// the reference. A desktop pass at the end shows the same flows unchanged.

const NEW_SHA = "feedfacefeedfacefeedfacefeedfacefeedface";
const CMDK = '[role="dialog"][aria-label="search"]';

const home = async (page: Page): Promise<void> => {
  await page.goto(`${BASE}/`);
  await expect(page.locator(".kb-head")).toBeVisible();
};

const openCmdk = async (page: Page): Promise<void> => {
  await page.getByRole("button", { name: /open search/i }).first().click();
  await expect(page.locator(CMDK)).toBeVisible();
};

const liveWatcherRequestClose = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as { __cw: { instances: { alive: boolean; requestClose(): void }[] } }).__cw.instances
      .filter((w) => w.alive)
      .at(-1)!
      .requestClose(),
  );

test.describe("phone overlays", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

  test("Cmdk: Back target, no footer, CloseWatcher closes, no target under 44", async ({ page }) => {
    await installCloseWatcherStub(page);
    await home(page);
    await openCmdk(page);
    const m = await measure(page, {
      back: { sel: '[data-testid="cmdk-back"]' },
      cmdk: { sel: ".cmdk" },
      input: { sel: ".cmdk__input" },
    });
    expect(m.back.box).not.toBeNull();
    expect(m.back.box!.w).toBeGreaterThanOrEqual(44);
    expect(m.back.box!.h).toBeGreaterThanOrEqual(44);
    expect(m.cmdk.box!.w).toBeGreaterThanOrEqual(SIZES[0].width - 1);
    expect(m.cmdk.box!.h).toBeGreaterThanOrEqual(SIZES[0].height - 1);
    await expect(page.locator(".cmdk__foot")).toHaveCount(0);
    await expect(page.getByRole("textbox", { name: "search query" })).toHaveAttribute("placeholder", "Search");
    expect(await sweepTargets(page, ".cmdk")).toEqual([]);

    await liveWatcherRequestClose(page);
    await expect(page.locator(CMDK)).toHaveCount(0);

    // The Back button closes it too.
    await openCmdk(page);
    await page.locator('[data-testid="cmdk-back"]').click();
    await expect(page.locator(CMDK)).toHaveCount(0);
  });

  test("Cmdk: with the keyboard up the input keeps focus and the first row is in view", async ({ page }) => {
    await home(page);
    await openCmdk(page);
    await keyboard(page, SIZES[0].width, SIZES[0].height, 480);
    const input = page.getByRole("textbox", { name: "search query" });
    await expect(input).toBeFocused();
    expect(await page.evaluate(() => document.activeElement?.getAttribute("aria-label"))).toBe("search query");
    const row = page.locator(".cmdk__body .cmdk__hit, .cmdk__body [role=option]").first();
    await expect(row).toBeVisible();
    const box = (await row.boundingBox())!;
    const vv = await page.evaluate(() => ({ h: window.visualViewport?.height ?? window.innerHeight }));
    expect(box.y).toBeGreaterThanOrEqual(0);
    expect(box.height).toBeGreaterThan(20);
    expect(box.y + box.height).toBeLessThanOrEqual(vv.h);
  });

  test("banners: with both conditions true one row shows and the body sits below it", async ({ page }) => {
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = (await res.json()) as Record<string, unknown>;
      await route.fulfill({ response: res, json: { ...j, build_sha: NEW_SHA } });
    });
    // Direct SSE transport so the page itself opens the stream. The first connect stays open for half a
    // second, as a daemon's does before it goes away: a stream that ends in the moment it opens is over
    // before the page has drawn itself connected, and the banner is for a page that was connected.
    // Later connects are refused until `up` flips.
    await page.addInitScript(() => {
      localStorage.setItem("kb:sse:transport", "direct");
      const real = window.fetch.bind(window);
      let served = false;
      window.fetch = (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        if (served || !url.includes("/api/events")) return real(input, init);
        served = true;
        const body = new ReadableStream({
          start(stream) {
            stream.enqueue(new TextEncoder().encode(": open\n\n"));
            setTimeout(() => stream.close(), 500);
          },
        });
        return Promise.resolve(new Response(body, { headers: { "content-type": "text/event-stream" } }));
      };
    });
    let up = false;
    await page.route("**/api/events**", (route) => (up ? route.continue() : route.abort("connectionrefused")));
    await home(page);
    await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true })));
    await expect(page.locator(".kb-daemon-down")).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('[data-testid="new-build-notice"]')).toHaveCount(0);
    await expect(page.locator(".kb-daemon-down")).toContainText("Offline, reconnecting");
    const both = await measure(page, { banner: { sel: ".kb-daemon-down" }, body: { sel: ".app > .body" } });
    expect(both.banner.box!.h).toBeLessThanOrEqual(44.5);
    expect(both.body.box!.y).toBeGreaterThanOrEqual(both.banner.box!.y + both.banner.box!.h - 0.5);
    await expect(page.locator("html")).toHaveAttribute("data-kb-banner", "");

    // The daemon comes back: the newer-version row alone, 44 px, the body below it.
    up = true;
    await expect(page.locator(".kb-daemon-down")).toHaveCount(0, { timeout: 40_000 });
    await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true })));
    await expect(page.locator('[data-testid="new-build-notice"]')).toBeVisible({ timeout: 20_000 });
    const alone = await measure(page, {
      banner: { sel: '[data-testid="new-build-notice"]' },
      body: { sel: ".app > .body" },
    });
    expect(alone.banner.box!.h).toBeLessThanOrEqual(44.5);
    expect(alone.body.box!.y).toBeGreaterThanOrEqual(alone.banner.box!.y + alone.banner.box!.h - 0.5);
    await expect(page.locator("html")).toHaveAttribute("data-kb-banner", "");
    expect(await sweepTargets(page, '[data-testid="new-build-notice"]')).toEqual([]);
  });

  test("toast: sits above the tab bar with 44 px hits", async ({ page }) => {
    await page.goto(`${BASE}/?captured=canon:sample-note.md`);
    const toast = page.locator('[data-kb-toast="ok"]').first();
    await expect(toast).toBeVisible({ timeout: 10_000 });
    const m = await measure(page, { toast: { sel: '[data-kb-toast="ok"]' }, tabbar: { sel: ".kb-tabbar" } });
    expect(m.tabbar.box).not.toBeNull();
    expect(m.toast.box!.y + m.toast.box!.h).toBeLessThanOrEqual(m.tabbar.box!.y);
    await expect(toast.locator(".kb-toast__icon")).toHaveCount(1);
    expect(await sweepTargets(page, ".kb-toasts")).toEqual([]);
    await toast.getByRole("button", { name: "dismiss" }).click();
    await expect(toast).toHaveCount(0);
  });
});

test.describe("phone overlays at 360", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: SIZES[1] });

  test("confirm: a slim sheet that fits, 44 px buttons, type-the-name gates the action", async ({ page }) => {
    await page.goto(`${BASE}/settings#admin`);
    await page.getByRole("button", { name: /^drain$/i }).click();
    const sheet = page.locator("[data-kb-sheet]");
    await expect(sheet).toBeVisible();
    await expect(page.locator("dialog.confirm")).toHaveCount(0);
    await expect(page.locator(".confirm__title").first()).toContainText("Drain the daemon?");
    const input = page.locator(".confirm__input");
    await expect(input).toBeFocused();
    const go = page.locator(".confirm__go");
    await expect(go).toBeDisabled();
    await input.fill("DRAIN");
    await expect(go).toBeEnabled();
    const m = await measure(page, {
      go: { sel: ".confirm__go" },
      cancel: { sel: ".confirm__cancel" },
      sheet: { sel: "[data-kb-sheet]" },
      input: { sel: ".confirm__input" },
    });
    expect(m.go.box!.h).toBeGreaterThanOrEqual(44);
    expect(m.cancel.box!.h).toBeGreaterThanOrEqual(44);
    expect(m.input.box!.h).toBeGreaterThanOrEqual(44);
    expect(m.sheet.box!.x).toBeGreaterThanOrEqual(0);
    expect(m.sheet.box!.x + m.sheet.box!.w).toBeLessThanOrEqual(SIZES[1].width + 0.5);
    expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
    expect(await sweepTargets(page, "[data-kb-sheet]", [".kb-sheet__handle"])).toEqual([]);
    await page.locator(".confirm__cancel").click();
    await expect(sheet).toHaveCount(0);
  });
});

test.describe("desktop is unchanged", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("Cmdk keeps its footer and text See-all; the toast stays bottom-right; confirm stays a dialog", async ({ page }) => {
    // Not from the Library: it has a search field of its own, and no launcher in the bar.
    await page.goto(`${BASE}/settings`);
    await page.getByRole("button", { name: /open search/i }).first().click();
    await expect(page.locator(CMDK)).toBeVisible();
    await expect(page.locator('[data-testid="cmdk-back"]')).toHaveCount(0);
    await expect(page.locator(".cmdk__foot .cmdk__seeall")).toContainText("See all in Search");
    await page.keyboard.press("Escape");
    await expect(page.locator(CMDK)).toHaveCount(0);

    await page.goto(`${BASE}/?captured=canon:sample-note.md`);
    const toast = page.locator('[data-kb-toast="ok"]').first();
    await expect(toast).toBeVisible({ timeout: 10_000 });
    await expect(toast.locator(".kb-toast__icon")).toHaveCount(1); // DKSHELLB: desktop toasts lead with the icon too
    const t = (await page.locator(".kb-toasts").boundingBox())!;
    expect(t.x + t.width).toBeGreaterThan(1280 - 40);
    expect(t.x).toBeGreaterThan(1280 / 2);

    await page.goto(`${BASE}/settings#admin`);
    await page.getByRole("button", { name: /^drain$/i }).click();
    await expect(page.locator("dialog.confirm")).toBeVisible();
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
    await page.locator(".confirm__cancel").click();
  });
});
