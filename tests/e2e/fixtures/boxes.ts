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
 * The boxes of several elements of one page or element, all read in the same instant. Two `boundingBox()` calls
 * can straddle a layout and compare one element with where the other used to be. Like a locator, a CSS selector
 * must match one element; `first` takes the first of several. `:scope` is the root itself.
 */
export async function boxesOf<K extends string>(
  root: Page | Locator,
  selectors: Record<K, string>,
  { first = false }: { first?: boolean } = {},
): Promise<Record<K, Box>> {
  const at = "goto" in root ? root.locator(":root") : root;
  const wanted = Object.entries<string>(selectors);
  const boxes = await at.evaluate(
    (el, { pairs, first }) => {
      const out: Record<string, Box> = {};
      for (const [name, sel] of pairs) {
        const all = sel === ":scope" ? [el] : [...el.querySelectorAll(sel)];
        if (all.length > 1 && !first) throw new Error(`${name} matches ${all.length} elements: ${sel}`);
        if (all.length === 0 || all[0].getClientRects().length === 0) throw new Error(`${name} has no box: ${sel}`);
        const r = all[0].getBoundingClientRect();
        out[name] = { x: r.x, y: r.y, width: r.width, height: r.height };
      }
      return out;
    },
    { pairs: wanted, first },
  );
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
