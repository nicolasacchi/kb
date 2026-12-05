import type { Page } from "@playwright/test";

// A one-finger vertical drag over `x`, from `y0` to `y1` in 12 steps, through CDP touch events.
// Shared by the SCROLLPIN and CVPHONE phone specs (moved out of SCROLLPIN unchanged).
export async function touchDrag(page: Page, x: number, y0: number, y1: number): Promise<void> {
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
