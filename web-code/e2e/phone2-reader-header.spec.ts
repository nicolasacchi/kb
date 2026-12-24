import { expect, test, type Page } from "@playwright/test";
import { CALLER_FILE, KNOWN_FILE, KNOWN_SYMBOL } from "./fixture-repo";
import { BASE, REPO_NAME } from "./helpers";
import { SIZES, cwLive, cwRequestClose, installCloseWatcherStub, noHorizontalOverflow, sweepTargets } from "./phone2-probe";

// PH2CREADA (PHUI2 CREAD-A) - the phone reader header, the More sheet, the path sheet, the one ref control,
// the slim rail-sheet head and pane 2's slim header. One case per moved verb, at the three phone sizes.
// Selector-only against the existing specs: nothing here renames a hook.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const FILE = `/r/${REPO_NAME}/${KNOWN_FILE}`;
const ROW = '[data-kbc-panechrome="1"]';

async function open(page: Page, size: { width: number; height: number }, path = FILE): Promise<void> {
  await page.setViewportSize(size);
  await page.goto(`${BASE}${path}`);
  await expect(page.locator(".kbc-codeview").first()).toContainText(KNOWN_SYMBOL, { timeout: 15_000 });
}

for (const size of SIZES) {
  const sz = `${size.width}x${size.height}`;

  test.describe(`reader header at ${sz}`, () => {
    test("the pane header is one row of at most 44 with the old top row folded in", async ({ page }) => {
      await open(page, size);
      const row = await page.locator(ROW).boundingBox();
      expect(row?.height ?? 999).toBeLessThanOrEqual(44.05);
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
      await expect(page.locator(".kbc-reader__top")).toHaveCount(0);
      // Exactly one burger and one tools toggle, both inside the pane header, burger first and tools last.
      await expect(page.locator("[data-kbc-burger]")).toHaveCount(1);
      await expect(page.locator("[data-kbc-inspector-toggle]")).toHaveCount(1);
      const xs = await page.evaluate((rowSel) => {
        const x = (s: string) => document.querySelector(`${rowSel} ${s}`)?.getBoundingClientRect().x ?? -1;
        return {
          burger: x("[data-kbc-burger]"),
          back: x("[data-kbc-panehist-back]"),
          fwd: x("[data-kbc-panehist-forward]"),
          file: x("[data-kbc-panechrome-file]"),
          comments: x("[data-kbc-comment-gutter-mode]"),
          more: x("[data-kbc-more-trigger]"),
          tools: x("[data-kbc-inspector-toggle]"),
        };
      }, ROW);
      expect(Object.values(xs).every((v) => v >= 0), JSON.stringify(xs)).toBe(true);
      expect([xs.burger, xs.back, xs.fwd, xs.file, xs.comments, xs.more, xs.tools]).toEqual(
        [xs.burger, xs.back, xs.fwd, xs.file, xs.comments, xs.more, xs.tools].slice().sort((a, b) => a - b),
      );
      // Every target in the row is at least 44.
      expect(await sweepTargets(page, ROW)).toEqual([]);
    });

    test("the burger opens the file tree drawer", async ({ page }) => {
      await open(page, size);
      await page.locator("[data-kbc-burger]").click();
      await expect(page.locator("[data-kbc-drawer]")).toBeVisible();
    });

    test("Comments cycles the gutter mode", async ({ page }) => {
      await open(page, size);
      const btn = page.locator("[data-kbc-comment-gutter-mode]");
      const before = await btn.getAttribute("data-kbc-comment-gutter-mode");
      await btn.click();
      await expect(btn).not.toHaveAttribute("data-kbc-comment-gutter-mode", before ?? "");
    });

    test("Tools opens a slim rail sheet: head at most 44, no 'reader tools' label, tab strip 44", async ({ page }) => {
      await open(page, size);
      await page.locator("[data-kbc-inspector-toggle]").click();
      const sheet = page.locator("#kbc-reader-sheet");
      await expect(sheet).toBeVisible();
      await expect(sheet).toHaveAttribute("role", "dialog");
      await expect(page.locator(".kbc-inspector__sheet-lab")).toHaveCount(0);
      await expect(sheet.getByText("reader tools", { exact: true })).toHaveCount(0);
      expect((await page.locator(".kbc-inspector__sheet-head").boundingBox())?.height ?? 999).toBeLessThanOrEqual(44.05);
      expect((await sheet.locator("[data-kbc-itab]").first().boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      expect((await sheet.locator(".kbc-inspector__subject").boundingBox())?.height ?? 999).toBeLessThanOrEqual(44.05);
      await expect(sheet.locator("[data-kbc-rail-pin]")).toBeVisible();
      for (const root of [".kbc-inspector__sheet-head", ".kbc-inspector__icons", ".kbc-inspector__subject"]) {
        expect(await sweepTargets(page, `#kbc-reader-sheet ${root}`), root).toEqual([]);
      }
      await page.locator("[data-kbc-inspector-sheet-close]").click();
      await expect(sheet).toBeHidden();
    });

    test("More: text size stepper, provenance choice, switches and Add to set", async ({ page }) => {
      await open(page, size);
      await page.locator("[data-kbc-more-trigger]").click();
      const more = page.locator("[data-kbc-more-sheet]");
      await expect(more.getByRole("group", { name: "Text size" })).toBeVisible();
      expect(await sweepTargets(page, "[data-kbc-more-sheet] .kb-more")).toEqual([]);

      const value = more.locator("[data-kbc-fontsize-stepper] output");
      const first = (await value.textContent()) ?? "";
      await more.getByRole("button", { name: "Increase code font size" }).click();
      await expect(value).not.toHaveText(first);
      await more.getByRole("button", { name: "Decrease code font size" }).click();
      await expect(value).toHaveText(first);

      const prov = more.locator("[data-kbc-provenance-mode]");
      await expect(prov).toHaveAttribute("data-kbc-provenance-mode", "off");
      await prov.getByRole("button", { name: "Dots" }).click();
      await expect(prov).toHaveAttribute("data-kbc-provenance-mode", "dots");
      await prov.getByRole("button", { name: "Age" }).click();
      await expect(prov).toHaveAttribute("data-kbc-provenance-mode", "age");
      await prov.getByRole("button", { name: "Off" }).click();
      await expect(prov).toHaveAttribute("data-kbc-provenance-mode", "off");

      for (const hook of [
        "data-kbc-wrap-toggle",
        "data-kbc-param-hints-toggle",
        "data-kbc-lenses-toggle",
        "data-kbc-sticky-toggle",
      ]) {
        const sw = more.locator(`[${hook}]`);
        const was = await sw.getAttribute("aria-checked");
        await sw.click();
        await expect(sw, hook).not.toHaveAttribute("aria-checked", was ?? "");
        await sw.click();
        await expect(sw, hook).toHaveAttribute("aria-checked", was ?? "");
      }

      await more.locator("[data-kbc-addset-trigger]").click();
      await expect(more.locator("[data-kbc-addset-menu]")).toBeVisible();
    });

    test("one ref control: the Spine chip stays, the pane's ref picker is gone", async ({ page }) => {
      await open(page, size);
      await expect(page.locator("[data-kbc-ref-chip]")).toBeVisible();
      await expect(page.locator(".kbc-refpicker")).toHaveCount(0);
    });

    test("the basename opens the path sheet: one breadcrumb nav, Back closes it once", async ({ page }) => {
      await installCloseWatcherStub(page);
      await open(page, size);
      await expect(page.locator('nav[aria-label="Breadcrumb"]')).toHaveCount(0);
      const len = await page.evaluate(() => history.length);
      const name = page.locator("[data-kbc-panechrome-file]");
      expect((await name.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      await name.click();
      const sheet = page.locator("#kbc-pathsheet");
      await expect(sheet).toBeVisible();
      await expect(page.locator('nav[aria-label="Breadcrumb"]')).toHaveCount(1);
      await expect(sheet.getByRole("button", { name: "Copy permalink" })).toBeVisible();
      await expect(sheet.getByRole("button", { name: "Open in other pane" })).toBeVisible();
      expect(await sweepTargets(page, "[data-kbc-pathsheet] .kbc-pathsheet", [".kbc-breadcrumbs__symbol"])).toEqual([]);
      expect(await cwLive(page)).toBe(1);
      await cwRequestClose(page);
      await expect(sheet).toHaveCount(0);
      expect(await cwLive(page)).toBe(0);
      expect(await page.evaluate(() => history.length)).toBe(len);
    });

    test("Open in other pane splits the file into pane 2", async ({ page }) => {
      await open(page, size);
      await page.locator("[data-kbc-panechrome-file]").click();
      await page.locator("#kbc-pathsheet").getByRole("button", { name: "Open in other pane" }).click();
      await expect(page.locator("#kbc-pathsheet")).toHaveCount(0);
      await expect(page.locator(".kbc-reader__pane")).toHaveCount(2);
    });

    test("pane 2 has a slim header (back, basename, close) and close drops ?pane2=", async ({ page }) => {
      const pane2 = encodeURIComponent(`${CALLER_FILE}@:`);
      await open(page, size, `${FILE}?pane2=${pane2}`);
      await expect(page.locator(".kbc-reader__pane")).toHaveCount(2);
      const p2 = page.locator('[data-kbc-panechrome="2"]');
      expect((await p2.boundingBox())?.height ?? 999).toBeLessThanOrEqual(44.05);
      await expect(p2.locator("[data-kbc-panehist-back]")).toBeVisible();
      await expect(p2.locator("[data-kbc-panehist-forward]")).toHaveCount(0);
      await expect(p2.locator("[data-kbc-panechrome-file]")).toBeVisible();
      await expect(p2.locator("[data-kbc-burger], [data-kbc-inspector-toggle], [data-kbc-more-trigger]")).toHaveCount(0);
      expect(await sweepTargets(page, '[data-kbc-panechrome="2"]')).toEqual([]);
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
      await p2.locator("[data-kbc-pane-close]").click();
      await expect(page.locator(".kbc-reader__pane")).toHaveCount(1);
      expect(page.url()).not.toContain("pane2=");
    });
  });
}

test.describe("desktop keeps the ref picker and the three provenance buttons", () => {
  test.use({ hasTouch: false, isMobile: false, viewport: { width: 1280, height: 800 } });

  test("1280x800: RefPicker present, no burger visible, provenance buttons in the toolbar", async ({ page }) => {
    await page.goto(`${BASE}${FILE}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 15_000 });
    await expect(page.locator(".kbc-refpicker")).toHaveCount(1);
    await expect(page.locator("[data-kbc-burger]")).toBeHidden();
    await expect(page.locator("[data-kbc-provenance-mode]")).toHaveCount(3);
    await expect(page.locator("[data-kbc-more-trigger]")).toHaveCount(0);
  });
});
