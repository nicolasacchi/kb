import { test, expect, type Page } from "@playwright/test";
import { PORT } from "./helpers";

// POLISH-WEB - the reader's Topics index (`.kb-toc-spy`) is absolutely positioned inside `.detail__main`; the
// artifact frame used to fill that whole box, so the index painted over the artifact's right edge at every
// desktop width. `styles/desk/reader.css` now reserves a gutter as padding on `.detail__main`. This pins the
// geometry: the index box and the artifact frame box never intersect at 1280x720 and 1440x900, with the
// inspector docked or collapsed, expanded or shrunk, and the index still works (`g t`, row jump).

test.use({ hasTouch: false });

const BASE = `http://127.0.0.1:${PORT}`;
const SIZES = [
  { width: 1280, height: 720 },
  { width: 1440, height: 900 },
];

type Box = { x: number; y: number; width: number; height: number };
const intersects = (a: Box, b: Box): boolean =>
  a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;

async function boxes(page: Page): Promise<{ toc: Box; frame: Box }> {
  const toc = await page.locator(".kb-toc-spy").first().boundingBox();
  const frame = await page.locator(".detail__frame").first().boundingBox();
  expect(toc, "toc box").not.toBeNull();
  expect(frame, "frame box").not.toBeNull();
  return { toc: toc as Box, frame: frame as Box };
}

for (const size of SIZES) {
  for (const collapsed of [false, true]) {
    for (const tocState of ["expanded", "shrunk"] as const) {
      test(`Topics index does not cover the artifact at ${size.width}x${size.height}, inspector ${collapsed ? "collapsed" : "docked"}, index ${tocState}`, async ({
        page,
      }) => {
        await page.setViewportSize(size);
        await page.addInitScript(
          ([c, t]) => {
            localStorage.setItem("kb:inspector-collapsed.detail", c);
            localStorage.setItem("kb:toc-spy.state", t);
          },
          [String(collapsed), tocState],
        );
        await page.goto(`${BASE}/a/canon/kitchen-sink.html`);
        await expect(page.locator(".detail__frame")).toBeVisible();
        await expect(page.locator(".kb-toc-spy")).toBeVisible({ timeout: 15_000 });
        // Let the layout settle (the iframe and the dock resize on first paint).
        await expect
          .poll(async () => {
            const { toc, frame } = await boxes(page);
            return intersects(toc, frame);
          })
          .toBe(false);
        const { toc, frame } = await boxes(page);
        expect(frame.width).toBeGreaterThan(400);
        expect(toc.x).toBeGreaterThanOrEqual(frame.x + frame.width);
        // No horizontal overflow from the gutter.
        const overflow = await page.evaluate(
          () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
        );
        expect(overflow).toBeLessThanOrEqual(0);
      });
    }
  }
}

test("the index still toggles with g t and its rows still jump, with the gutter reserved", async ({ page }) => {
  await page.setViewportSize(SIZES[0]);
  await page.addInitScript(() => localStorage.setItem("kb:toc-spy.state", "expanded"));
  await page.goto(`${BASE}/a/canon/kitchen-sink.html`);
  await expect(page.locator(".kb-toc-spy__row").nth(1)).toBeVisible({ timeout: 15_000 });
  await page.keyboard.press("g");
  await page.keyboard.press("t");
  await expect(page.locator(".kb-toc-spy--shrunk")).toBeVisible();
  {
    const { toc, frame } = await boxes(page);
    expect(intersects(toc, frame)).toBe(false);
  }
  await page.keyboard.press("g");
  await page.keyboard.press("t");
  await expect(page.locator(".kb-toc-spy--shrunk")).toHaveCount(0);
  await expect(page.locator(".kb-toc-spy__row").nth(1)).toBeVisible();
  await page.locator(".kb-toc-spy__row .kb-toc-spy__item").nth(2).click();
  await expect
    .poll(() => page.frameLocator(".detail__frame").locator("body").evaluate(() => window.scrollY))
    .toBeGreaterThan(20);
});
