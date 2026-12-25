import { test, expect, type Page } from "./test";
import { PORT } from "./helpers";
import { SETTLE, boxesOf, type Box } from "./fixtures/boxes";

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

const intersects = (a: Box, b: Box): boolean =>
  a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;

const boxes = (page: Page): Promise<{ toc: Box; frame: Box }> =>
  boxesOf(page, { toc: ".kb-toc-spy", frame: ".detail__frame" }, { first: true });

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
        await expect(async () => {
          const { toc, frame } = await boxes(page);
          expect(intersects(toc, frame)).toBe(false);
          expect(frame.width).toBeGreaterThan(400);
          expect(toc.x).toBeGreaterThanOrEqual(frame.x + frame.width);
        }).toPass(SETTLE);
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
  await expect(async () => {
    const { toc, frame } = await boxes(page);
    expect(intersects(toc, frame)).toBe(false);
  }).toPass(SETTLE);
  await page.keyboard.press("g");
  await page.keyboard.press("t");
  await expect(page.locator(".kb-toc-spy--shrunk")).toHaveCount(0);
  await expect(page.locator(".kb-toc-spy__row").nth(1)).toBeVisible();
  await page.locator(".kb-toc-spy__row .kb-toc-spy__item").nth(2).click();
  await expect
    .poll(() => page.frameLocator(".detail__frame").locator("body").evaluate(() => window.scrollY))
    .toBeGreaterThan(20);
});

// A window that is half a screen: the document keeps the room. The dock starts as its icon rail, the index as
// its thin rail once the dock is open, and neither ever lies over the page by itself.
test("a 1024 px window: the dock starts as a rail, opens on demand, and the index never covers the page", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.goto(`${BASE}/a/canon/kitchen-sink.html`);
  await expect(page.locator(".kb-pinsp--rail")).toBeVisible();
  await expect(page.locator(".kb-toc-spy")).toBeVisible({ timeout: 15_000 });
  await expect(async () => {
    const { toc, frame } = await boxes(page);
    expect(intersects(toc, frame)).toBe(false);
    expect(frame.width).toBeGreaterThan(760);
  }).toPass(SETTLE);

  await page.locator('[data-kb-act="dock-comments"]').click();
  await expect(page.locator(".comments-panel")).toBeVisible();
  await expect(page.locator(".kb-toc-spy--shrunk")).toBeVisible();
  const settled = async (): Promise<Box> => {
    let frame: Box | undefined;
    await expect(async () => {
      const b = await boxes(page);
      expect(intersects(b.toc, b.frame)).toBe(false);
      expect(b.frame.width).toBeGreaterThan(600);
      frame = b.frame;
    }).toPass(SETTLE);
    return frame!;
  };
  const before = await settled();

  // Opened, it lies over the page and the page does not move; Escape closes only the index.
  await page.locator(".kb-toc-spy--shrunk").click();
  await expect(page.locator(".kb-toc-spy--over")).toBeVisible();
  const { frame } = await boxesOf(page, { frame: ".detail__frame" }, { first: true });
  expect(Math.abs(frame.width - before.width)).toBeLessThanOrEqual(1);
  await page.keyboard.press("Escape");
  await expect(page.locator(".kb-toc-spy--shrunk")).toBeFocused();
  await expect(page).toHaveURL(/kitchen-sink\.html/);
  await expect(page.locator(".comments-panel")).toBeVisible();
});

test("the dock's edge widens it, and the width is kept over a reload", async ({ page }) => {
  await page.setViewportSize(SIZES[1]);
  await page.goto(`${BASE}/a/canon/kitchen-sink.html`);
  const dock = page.locator(".kb-dock");
  const width = () => dock.evaluate((el) => Math.round(el.getBoundingClientRect().width));
  await expect.poll(width).toBe(360);
  const box = (await page.locator(".kb-dock__grip").boundingBox())!;
  await page.mouse.move(box.x + 2, box.y + 300);
  await page.mouse.down();
  await page.mouse.move(box.x - 98, box.y + 300, { steps: 5 });
  await page.mouse.up();
  await expect.poll(width).toBe(460);
  await page.reload();
  await expect.poll(width).toBe(460);
});
