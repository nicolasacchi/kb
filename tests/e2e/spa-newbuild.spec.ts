import { test, expect, type Page } from "./fixtures/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// NEWBUILD — an already-open tab learns the daemon is on a newer build than its own bundle.
// The identity answer is rewritten AFTER load (a redeploy), then a persisted `pageshow` (the
// bfcache-restore trigger) makes the SPA re-read it. Transport is the fake tap.

const NEW_SHA = "feedfacefeedfacefeedfacefeedfacefeedface";

type Stats = { inputs: string[] };

async function open(page: Page, mode: { sha: string | null }, vp = "[data-kb-term]"): Promise<Stats> {
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 100 })) as Stats;
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({
      response: res,
      json: { ...j, terminal_admitted: true, ...(mode.sha === null ? {} : { build_sha: mode.sha }) },
    });
  });
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(page.locator(vp)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  return stats;
}

async function restore(page: Page): Promise<void> {
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true })));
}

/// The notice's box must not intersect the target's box (when the target is laid out). All boxes are read at
/// once, so a layout between two reads cannot fake an overlap.
async function expectClear(page: Page, sel: string): Promise<void> {
  const overlaps = () =>
    page.evaluate((s) => {
      const n = document.querySelector('[data-testid="new-build-notice"]')!.getBoundingClientRect();
      return [...document.querySelectorAll(s)]
        .map((el) => el.getBoundingClientRect())
        .filter((b) => b.width > 0 && b.height > 0 && n.left < b.right && b.left < n.right && n.top < b.bottom && b.top < n.bottom).length;
    }, sel);
  await expect.poll(overlaps, { message: `notice overlaps ${sel}` }).toBe(0);
}

const typed = (stats: Stats): string =>
  stats.inputs
    .map((f) => JSON.parse(f) as { t: string; data?: string })
    .filter((m) => m.t === "input")
    .map((m) => m.data ?? "")
    .join("");

test.describe("NEWBUILD notice on the terminal page", () => {
  test("desktop 1280x720: shown after a settled new sha, typing still reaches the terminal", async ({ page }) => {
    test.skip(test.info().project.name !== "chromium", "desktop chromium only");
    await page.setViewportSize({ width: 1280, height: 720 });
    const mode: { sha: string | null } = { sha: null };
    const stats = await open(page, mode);
    // Two settle reads (2 s apart) must have completed, and the page must have acted on the second, before
    // "no notice" means anything: a response is seen here before the page has read its body and rendered.
    const first = page.waitForResponse((r) => r.url().includes("/api/identity"), { timeout: 10_000 });
    await restore(page);
    await first;
    const second = await page.waitForResponse((r) => r.url().includes("/api/identity"), { timeout: 10_000 }); // settle read #2
    await second.finished();
    await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
    await expect(page.locator('[data-testid="new-build-notice"]')).toHaveCount(0);

    mode.sha = NEW_SHA;
    await restore(page);
    await expect(page.locator('[data-testid="new-build-notice"]')).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('[data-testid="new-build-notice"]')).toContainText("Reloading does not end your open terminals");

    await expect(page.locator('[data-testid="new-build-notice"]')).toHaveAttribute("data-slot", "term");
    await expectClear(page, "[data-kb-term-input]");
    await page.locator("[data-kb-term]").click();
    await page.keyboard.type("newbuild-marker");
    await expect.poll(() => typed(stats)).toContain("newbuild-marker");

    await page.locator('[data-testid="new-build-dismiss"]').click();
    await expect(page.locator('[data-testid="new-build-notice"]')).toHaveCount(0);
  });

  test("an unknown or dev daemon stamp never shows the notice", async ({ page }) => {
    test.skip(test.info().project.name !== "chromium", "desktop chromium only");
    const mode: { sha: string | null } = { sha: null };
    await open(page, mode);
    for (const sha of ["unknown", "0.0.0-dev", ""]) {
      mode.sha = sha;
      const reads = page.waitForResponse((r) => r.url().includes("/api/identity"));
      await restore(page);
      await reads;
      // An empty stamp ends the check at the first read (nothing to settle); the others take a second one.
      if (sha !== "") await page.waitForResponse((r) => r.url().includes("/api/identity")); // settle read #2
      await expect(page.locator('[data-testid="new-build-notice"]')).toHaveCount(0);
    }
  });
});

test.describe("NEWBUILD notice on the phone terminal", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("390x844: shown with 44px targets, typing still reaches the terminal", async ({ page }) => {
    test.skip(test.info().project.name !== "chromium", "chromium only");
    await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "1"));
    const mode: { sha: string | null } = { sha: null };
    const stats = await open(page, mode, "[data-kb-term-viewport]");
    mode.sha = NEW_SHA;
    await restore(page);
    const notice = page.locator('[data-testid="new-build-notice"]');
    await expect(notice).toBeVisible({ timeout: 20_000 });
    await expect(notice).toHaveAttribute("data-slot", "term");
    await expectClear(page, "[data-kb-term-input]");
    await expectClear(page, ".kb-term-phone__header, [data-kb-term-header]");
    for (const id of ["new-build-reload", "new-build-dismiss"]) {
      const box = (await page.locator(`[data-testid="${id}"]`).boundingBox())!;
      expect(box.height).toBeGreaterThanOrEqual(44);
    }
    // The notice never took focus.
    expect(await page.evaluate(() => document.activeElement?.hasAttribute("data-kb-term-input") ?? false)).toBe(false);

    const vis = (await page.locator(".kb-term-phone__watch").boundingBox())!;
    await page.touchscreen.tap(vis.x + 60, vis.y + vis.height - 60);
    await expect(page.locator("[data-kb-term-input]")).toBeFocused();
    await page.keyboard.insertText("newbuild-marker");
    await expect.poll(() => typed(stats)).toBe("newbuild-marker");
    await expect(notice).toBeVisible();
  });
});
