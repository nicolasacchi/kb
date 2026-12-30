import { test, expect, type Page } from "./test";
import {
  BASE,
  armTypingProbe,
  escapeIn,
  hasRealCloseWatcher,
  installCloseWatcherStub,
} from "./helpers";

// PHUI2 unit 0b - the 390x844 cases of spa-close-request.spec.ts, moved out unchanged (same describe
// titles, same assertions) so the phone units that own a sheet edit a file of their own. The desktop
// parity block stays in spa-close-request.spec.ts. Same CloseWatcher stub semantics (helpers.ts).

const ARTIFACT = "/a/canon/kitchen-sink.html";

const cw = (page: Page) =>
  page.evaluate(() => {
    const c = (window as unknown as { __cw: { made: number; live: number } }).__cw;
    return { made: c.made, live: c.live };
  });
const live = (page: Page) => cw(page).then((c) => c.live);
const requestClose = (page: Page) =>
  page.evaluate(() =>
    (
      window as unknown as { __cw: { instances: { requestClose(): void }[] } }
    ).__cw.instances
      .filter((w) => (w as unknown as { alive: boolean }).alive)
      .at(-1)!
      .requestClose(),
  );

test.describe("close request: reader sheet and nav sheets (390x844)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  // invariant:30
  test("reader sheet: Back closes it, no history entry; Esc and scrim release the watcher", async ({
    page,
  }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}${ARTIFACT}`);
    const detail = page.locator(".detail");
    await expect(page.locator('[data-kb-act="inspect"]')).toBeVisible();
    // Nothing is watched with no sheet open, so Back still leaves.
    expect((await cw(page)).made).toBe(0);
    const len = await page.evaluate(() => history.length);

    await page.locator('[data-kb-act="inspect"]').click();
    await expect(detail).toHaveClass(/detail--inspector-open/);
    expect(await live(page)).toBe(1);
    await requestClose(page);
    await expect(detail).not.toHaveClass(/detail--inspector-open/);
    await expect(page.locator(".kb-pinsp")).toBeHidden();
    expect(await live(page)).toBe(0);
    expect(await page.evaluate(() => history.length)).toBe(len);

    // Back, Esc, the handle and the scrim are the ways out.
    await page.locator('[data-kb-act="inspect"]').click();
    await expect(detail).toHaveClass(/detail--inspector-open/);
    await page.keyboard.press("Escape");
    await expect(detail).not.toHaveClass(/detail--inspector-open/);
    expect(await live(page)).toBe(0);

    // the handle
    await page.locator('[data-kb-act="inspect"]').click();
    await expect(detail).toHaveClass(/detail--inspector-open/);
    await page.getByRole("button", { name: "Close the panel" }).click();
    await expect(detail).not.toHaveClass(/detail--inspector-open/);
    expect(await live(page)).toBe(0);

    // scrim
    await page.locator('[data-kb-act="inspect"]').click();
    await expect(detail).toHaveClass(/detail--inspector-open/);
    await page.locator(".kb-pinsp-scrim").click({ position: { x: 195, y: 24 } });
    await expect(detail).not.toHaveClass(/detail--inspector-open/);
    expect(await live(page)).toBe(0);
  });

  // invariant:30
  test("a focused artifact iframe is blurred when the sheet opens from inside it", async ({
    page,
  }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}${ARTIFACT}`);
    const frame = page.frameLocator(".detail__frame");
    await frame.locator("h1").first().click();
    expect(await page.evaluate(() => document.activeElement?.tagName)).toBe("IFRAME");

    await frame.locator(":root").evaluate(() => {
      window.parent.postMessage({ type: "cm:focus", commentId: "ah4-probe" }, "*");
    });
    await expect(page.locator(".detail")).toHaveClass(/detail--inspector-open/);
    expect(await live(page)).toBe(1);
    await expect
      .poll(() => page.evaluate(() => document.activeElement?.tagName))
      .not.toBe("IFRAME");
  });

  test("kb NavSheet answers the close request", async ({ page }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}/`);
    await page.locator("[data-kb-spine-menu]").click();
    await expect(page.locator("[data-kb-sheet]")).toBeVisible();
    expect(await live(page)).toBe(1);
    await requestClose(page);
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
    expect(await live(page)).toBe(0);
  });

  test("the Filter sheet of Search answers the close request", async ({ page }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}/search?q=kitchen&kind=documents`);
    await page.locator(".kb-search .kb-lib__head").getByRole("button", { name: /^Filter/ }).click();
    const drawer = page.getByRole("dialog", { name: "Filter" });
    await expect(drawer).toBeVisible();
    expect(await live(page)).toBe(1);
    await requestClose(page);
    await expect(drawer).toHaveCount(0);
    expect(await live(page)).toBe(0);
  });

  test("slate composer and history sheets answer the close request", async ({ page, request }) => {
    await installCloseWatcherStub(page);
    const tag = Date.now().toString(36);
    const slug = `e2e-close-request-${tag}`;
    // One post through the slate's one write route, so the board renders.
    const r = await request.post(`${BASE}/api/slates/${slug}/posts`, {
      data: {
        prov: { harness: "codex", origin: "agent", session_id: `e2e-close-request-${tag}` },
        kind: "now",
        line: "close request probe",
      },
      headers: { "Content-Type": "application/json" },
    });
    expect(r.status(), await r.text()).toBeLessThan(300);
    await page.goto(`${BASE}/slates/${slug}`);
    await expect(page.getByRole("status", { name: /now and warnings/i })).toBeVisible({
      timeout: 15_000,
    });
    expect((await cw(page)).made).toBe(0);
    const len = await page.evaluate(() => history.length);

    await page.locator('[data-act="compose"]').click();
    const composer = page.locator("#slate-composer");
    await expect(composer).toBeVisible();
    expect(await live(page)).toBe(1);
    await requestClose(page);
    await expect(composer).toBeHidden();
    expect(await live(page)).toBe(0);

    await page.locator('[data-act="history"]').click();
    const hist = page.locator("#slate-history");
    await expect(hist).toBeVisible();
    expect(await live(page)).toBe(1);
    await requestClose(page);
    await expect(hist).toBeHidden();
    await expect(page).not.toHaveURL(/history=1/);
    expect(await live(page)).toBe(0);
    expect(await page.evaluate(() => history.length)).toBe(len);
  });
});

test.describe("close request: typing guards on the REAL CloseWatcher (390x844)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  // Spec item 2, the call site's `ignoreEscape`: no stub here. An Esc typed in
  // an INPUT, TEXTAREA or contentEditable inside the open reader sheet reaches
  // the platform close request (the keydown arrives at window un-prevented),
  // and only the guard keeps the sheet open. Fails if detail.tsx drops it.
  // invariant:30
  test("a typed Esc inside the open reader sheet never closes it; a bare Esc still does", async ({
    page,
  }) => {
    await page.goto(`${BASE}${ARTIFACT}`);
    expect(await hasRealCloseWatcher(page), "Playwright Chromium ships CloseWatcher").toBe(true);
    const detail = page.locator(".detail");
    await page.locator('[data-kb-act="inspect"]').click();
    await expect(detail).toHaveClass(/detail--inspector-open/);
    await armTypingProbe(page, ".kb-pinsp");

    for (const kind of ["textarea", "input", "editable"]) {
      const prevented = await escapeIn(page, `[data-ah4-typing="${kind}"]`);
      expect(prevented, `${kind}: the Esc reached the close request`).toBe(false);
      await expect(detail, `${kind}: the sheet stays open`).toHaveClass(/detail--inspector-open/);
    }

    // A bare Esc on a non-typing target still dismisses (the existing Esc effect).
    await escapeIn(page, "[data-ah4-plain]");
    await expect(detail).not.toHaveClass(/detail--inspector-open/);
  });
});
