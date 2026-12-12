import { test, expect, type Page } from "@playwright/test";
import { PORT } from "./helpers";

// OL FX4 — semantic zoom: ctrl-wheel (trackpad pinch) and the `-` / `=` keys
// step the Library atlas <-> index <-> shelf through ?view=.
const libUrl = (view: string) => `http://127.0.0.1:${PORT}/?kb=canon${view === "grid" ? "" : `&view=${view}`}`;

/// Dispatches a ctrl-wheel and returns whether the page's default (browser zoom) was prevented.
async function pinch(page: Page, selector: string, deltaY: number): Promise<boolean> {
  return page.locator(selector).first().evaluate((el, dy) => {
    const e = new WheelEvent("wheel", { deltaY: dy, ctrlKey: true, bubbles: true, cancelable: true });
    el.dispatchEvent(e);
    return e.defaultPrevented;
  }, deltaY);
}
/// Dispatches a ctrl-wheel and, in the SAME task (one clock reading window), a
/// second one standing for the tail of that gesture. Returns the tail's
/// `defaultPrevented`: the settle window (350 ms on performance.now()) swallows
/// it only if it is dispatched inside the window, which two separate
/// evaluate round trips cannot promise on a loaded runner.
async function pinchWithTail(page: Page, selector: string, deltaY: number): Promise<boolean> {
  return page.locator(selector).first().evaluate((el, dy) => {
    el.dispatchEvent(new WheelEvent("wheel", { deltaY: dy, ctrlKey: true, bubbles: true, cancelable: true }));
    const tail = new WheelEvent("wheel", { deltaY: dy, ctrlKey: true, bubbles: true, cancelable: true });
    el.dispatchEvent(tail);
    return tail.defaultPrevented;
  }, deltaY);
}
const settle = (page: Page) => page.waitForTimeout(450);
const view = (page: Page) => new URL(page.url()).searchParams.get("view") ?? "grid";

test.describe("Semantic zoom", () => {
  test.beforeEach(async ({ page }) => {
    await page.addInitScript(() => localStorage.removeItem("kb:prefs"));
  });

  test("pinch steps shelf -> index -> atlas and back, one level per gesture", async ({ page }) => {
    await page.goto(libUrl("grid"));
    await expect(page.getByTestId("zoom-indicator")).toBeVisible();
    // pinch in = zoom out; the tail of the same gesture (same task) must not
    // take a second step. Its defaultPrevented is true for swallow AND step, so
    // the view check below is what pins "no second step".
    expect(await pinchWithTail(page, ".gallery", 120)).toBe(true);
    await expect.poll(() => view(page)).toBe("list");
    await page.waitForTimeout(100);
    expect(view(page)).toBe("list");
    await settle(page);
    await pinch(page, ".gallery", 120);
    await expect.poll(() => view(page)).toBe("atlas");
    await expect(page.getByTestId("zoom-live")).toHaveText("Library view: Atlas");
    await settle(page);
    await pinch(page, ".gallery", -120);
    await expect.poll(() => view(page)).toBe("list");
    await settle(page);
    await pinch(page, ".gallery", -120);
    await expect.poll(() => view(page)).toBe("grid");
  });

  test("no step at the ends of the ladder, and the browser zoom is not prevented", async ({ page }) => {
    await page.goto(libUrl("grid"));
    expect(await pinch(page, ".gallery", -120)).toBe(false); // Shelf: nothing further in
    await page.waitForTimeout(500);
    expect(view(page)).toBe("grid");
    await page.goto(libUrl("atlas"));
    await expect(page.getByTestId("zoom-indicator")).toBeVisible();
    expect(await pinch(page, ".gallery", 120)).toBe(false); // Atlas: nothing further out
    await page.waitForTimeout(500);
    expect(view(page)).toBe("atlas");
  });

  test("no step over the Spine, the sidebar or the ViewBar", async ({ page }) => {
    await page.goto(libUrl("list"));
    await expect(page.getByTestId("zoom-indicator")).toBeVisible();
    expect(await pinch(page, "[data-kb-spine]", -120)).toBe(false);
    expect(await pinch(page, ".kb-gallery-viewbar", -120)).toBe(false);
    if ((await page.locator("aside.kb-side").count()) > 0) {
      expect(await pinch(page, "aside.kb-side", -120)).toBe(false);
    }
    await page.waitForTimeout(500);
    expect(view(page)).toBe("list");
  });

  test("no step with the preference off", async ({ page }) => {
    await page.goto(libUrl("list"));
    await page.evaluate(() => {
      const p = JSON.parse(localStorage.getItem("kb:prefs") || "{}");
      localStorage.setItem("kb:prefs", JSON.stringify({ ...p, pinchZoom: false }));
    });
    await pinch(page, ".gallery", -120);
    await page.waitForTimeout(500);
    expect(view(page)).toBe("list");
  });

  test("the indicator is hidden off the ladder", async ({ page }) => {
    await page.goto(libUrl("history"));
    await expect(page.locator(".kb-gallery-viewbar")).toBeVisible();
    await expect(page.getByTestId("zoom-indicator")).toHaveCount(0);
    await pinch(page, ".gallery", -120);
    await page.waitForTimeout(500);
    expect(view(page)).toBe("history");
  });

  test("- and = step the ladder from the keyboard", async ({ page }) => {
    // DIAGNOSTICS ONLY: run 48839713684 saw one "-" land on atlas (two rungs)
    // once and never again; the cause is unestablished. Record every URL the
    // page takes so a recurrence names the sequence instead of just "atlas".
    const urls: string[] = [];
    page.on("framenavigated", (f) => {
      if (f === page.mainFrame()) urls.push(new URL(f.url()).search);
    });
    await page.addInitScript(() => {
      (window as unknown as { __zk: string[] }).__zk = [];
      window.addEventListener(
        "keydown",
        (e) => (window as unknown as { __zk: string[] }).__zk.push(`${e.key}${e.repeat ? "(repeat)" : ""}@${Math.round(performance.now())}`),
        true,
      );
    });
    const poll = async (want: string) => {
      try {
        await expect.poll(() => view(page)).toBe(want);
      } catch (e) {
        const keys = await page.evaluate(() => (window as unknown as { __zk?: string[] }).__zk ?? []).catch(() => []);
        throw new Error(`${(e as Error).message}\nnavigations: ${urls.join(" | ")}\nkeydowns: ${keys.join(" ")}`);
      }
    };
    await page.goto(libUrl("list"));
    await expect(page.getByTestId("zoom-indicator")).toBeVisible();
    await page.keyboard.press("=");
    await poll("grid");
    await page.keyboard.press("-");
    await poll("list");
    await page.keyboard.press("-");
    await poll("atlas");
  });

  test.describe("phone", () => {
    test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });
    test("pinch is inert and the indicator is hidden", async ({ page }) => {
      await page.goto(libUrl("list"));
      await expect(page.locator(".kb-gallery-viewbar")).toBeVisible();
      await expect(page.getByTestId("zoom-indicator")).toHaveCount(0);
      expect(await pinch(page, ".gallery", -120)).toBe(false);
      await page.waitForTimeout(500);
      expect(view(page)).toBe("list");
    });
  });
});
