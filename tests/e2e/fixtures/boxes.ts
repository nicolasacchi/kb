import type { Locator, Page } from "@playwright/test";

export interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** For `expect(async () => ...).toPass(SETTLE)` around a comparison: the page may still be laying itself out. */
export const SETTLE = { timeout: 10_000 };

/**
 * The boxes of several elements of one page or element (the first match of each CSS selector), all read in the
 * same instant. Two `boundingBox()` calls can straddle a layout and compare one element with where the other
 * used to be. `:scope` is the root itself.
 */
export async function boxesOf<K extends string>(root: Page | Locator, selectors: Record<K, string>): Promise<Record<K, Box>> {
  const at = "goto" in root ? root.locator(":root") : root;
  const wanted = Object.entries<string>(selectors);
  const boxes = await at.evaluate((el, pairs) => {
    const out: Record<string, Box> = {};
    for (const [name, sel] of pairs) {
      const found = sel === ":scope" ? el : el.querySelector(sel);
      if (!found || found.getClientRects().length === 0) throw new Error(`${name} has no box: ${sel}`);
      const r = found.getBoundingClientRect();
      out[name] = { x: r.x, y: r.y, width: r.width, height: r.height };
    }
    return out;
  }, wanted);
  return boxes as Record<K, Box>;
}

/** The boxes of every element of `list`, read in the same instant. */
export async function boxesOfAll(list: Locator): Promise<Box[]> {
  return list.evaluateAll((els) =>
    els.map((el) => {
      const r = el.getBoundingClientRect();
      return { x: r.x, y: r.y, width: r.width, height: r.height };
    }),
  );
}
