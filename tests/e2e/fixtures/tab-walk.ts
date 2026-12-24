import type { Locator, Page } from "@playwright/test";

// Where the Tab key goes, and what may take the focus. A surface that covers the page (the reader full
// screen, the maximised terminal, the phone's More sheet) keeps Tab inside itself.

/**
 * Press `key` `presses` times and name where the focus stood after each press: the test id of a control
 * under `inside`, `outside: ...` for a control anywhere else, `page` for no control at all (past the last
 * one the focus is the browser's own for one press).
 */
export async function tabStops(page: Page, inside: string, key: "Tab" | "Shift+Tab", presses: number): Promise<string[]> {
  const stops: string[] = [];
  for (let i = 0; i < presses; i += 1) {
    await page.keyboard.press(key);
    stops.push(
      await page.evaluate((sel) => {
        const at = document.activeElement;
        if (at === null || at === document.body || at === document.documentElement) return "page";
        const name = at.getAttribute("data-testid") ?? (at.getAttribute("class") || at.tagName.toLowerCase());
        return at.closest(sel) ? name : `outside: ${name}`;
      }, inside),
    );
  }
  return stops;
}

/** The stops of a walk that are outside the surface. */
export const strayStops = (stops: readonly string[]): string[] => stops.filter((s) => s.startsWith("outside: "));

/** Can this control be focused now? It has the focus afterwards when it can. */
export const takesFocus = (control: Locator): Promise<boolean> =>
  control.evaluate((el) => {
    (el as HTMLElement).focus();
    return document.activeElement === el;
  });
