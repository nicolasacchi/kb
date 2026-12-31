import { expect, type Page } from "@playwright/test";
import { pressTermMoreRow } from "./term-more";

// The reader (the Conversation view over a terminal) as a spec reaches it. It opens ONLY by the reader's
// own act: on the desktop the title bar's Conversation icon (or its More row, the same action), on the
// phone the title bar's Conversation icon. No wheel, drag, scrollbar or key opens it, and none closes it:
// it closes by its own Close button, by the same icon, and by Esc while the keyboard is inside it.
// Every spec that needs it open goes through these openers, so the rule lives in one place.

export const READER = "[data-kb-convview]";
export const READER_SCROLL = '[data-testid="convview-scroll"]';
export const READER_BAR = '[data-testid="convview-bar"]';
export const READER_CLOSE = '[data-testid="convview-close"]';
/** The desktop panel root: it wears `data-kb-reader="full" | "pane"` while the reader is open. */
export const PANEL = '[data-testid="kb-terminal"]';
/** The desktop title bar's Conversation icon, and the More row that is the same action. */
export const BAR_CONVERSATION = '[data-testid="kb-term-bar-conversation"]';
export const MORE_CONVERSATION = "kb-term-conversation";
/** The phone title bar's Conversation icon (the reading slot of a terminal that has a conversation). */
export const PHONE_CONVERSATION = '[data-testid="kb-term-phone-conv-btn"]';
/** The phone's box of the open view (it covers the watch area from its top). */
export const PHONE_CONV = ".kb-term-phone__conv";

/** The reader's remembered choices (localStorage). */
export const READER_FULL_KEY = "kb-term-convview-full";
export const READER_FONT_KEY = "kb-term-convview-font";
export const READER_WIDTH_KEY = "kb-term-convview-width";

export type ReaderMode = "full" | "pane";

/**
 * Store the desktop reader's mode before the page loads (the default is full screen). A spec about
 * the in-pane geometry, or about the panel's own title bar while the reader is open, asks for "pane".
 * Written once: a choice the test makes later survives a reload.
 */
export async function seedReaderMode(page: Page, mode: ReaderMode): Promise<void> {
  await page.addInitScript(
    ([key, value]) => {
      if (window.localStorage.getItem(key) === null) window.localStorage.setItem(key, value);
    },
    [READER_FULL_KEY, mode === "full" ? "1" : "0"] as const,
  );
}

/** Desktop: open the reader by the title bar's Conversation icon (its More row when the icon is folded). */
export async function openReader(page: Page): Promise<void> {
  // A bar that is getting narrower folds the icon into More while it is being pressed.
  const pressed =
    (await page.locator(BAR_CONVERSATION).isVisible()) &&
    (await page.locator(BAR_CONVERSATION).click({ timeout: 3_000 }).then(
      () => true,
      () => false,
    ));
  if (!pressed) await pressTermMoreRow(page, MORE_CONVERSATION);
  await expect(page.locator(READER)).toBeVisible({ timeout: 10_000 });
}

/** Close the reader by its own Close button (desktop and phone). */
export async function closeReader(page: Page): Promise<void> {
  await page.locator(READER_CLOSE).click();
  await expect(page.locator(READER)).toHaveCount(0);
}

/** Phone: open the view by the title bar's Conversation icon. */
export async function openPhoneReader(page: Page, timeout = 12_000): Promise<void> {
  await page.locator(PHONE_CONVERSATION).click();
  await expect(page.locator(PHONE_CONV)).toBeVisible({ timeout });
}

/**
 * Wait until no older turn is on its way into the list (the number of turns in it has stopped changing) and
 * return that number. The list opens on the newest turns and loads older ones above while it stands near
 * its top; the reading place is kept when they land, so `scrollTop` moves and the text does not. A scroll
 * position is read only after this, and "at the very top" is true only once every turn is in the list.
 */
export async function turnsSettled(page: Page): Promise<number> {
  const count = (): Promise<number> => page.locator('[data-testid="convview-turn"]').count();
  let n = await count();
  for (let quiet = 0; quiet < 3; ) {
    await page.waitForTimeout(250);
    const now = await count();
    quiet = now === n ? quiet + 1 : 0;
    n = now;
  }
  return n;
}

/** `full`, `pane`, or null while the reader is closed. */
export const readerMode = (page: Page): Promise<string | null> => page.locator(PANEL).getAttribute("data-kb-reader");

/** Every grid request the page sends from now on (`take-size`, `release-size`, `resize`), by its last path segment. */
export function recordGridCalls(page: Page): string[] {
  const calls: string[] = [];
  page.on("request", (r) => {
    const m = /\/api\/terms\/[^/]+\/(take-size|release-size|resize|size)$/.exec(r.url());
    if (r.method() === "POST" && m) calls.push(m[1]);
  });
  return calls;
}

/** What the page typed into the fake tap's socket so far (the `input` frames, joined). */
export const typedInto = (stats: { inputs: string[] }): string =>
  stats.inputs
    .map((f) => JSON.parse(f) as { t: string; data?: string })
    .filter((m) => m.t === "input")
    .map((m) => m.data ?? "")
    .join("");

/** The desktop xterm's scroll position: `y` is the viewport's first row, `base` the live bottom. */
export const termScroll = (page: Page): Promise<{ y: number; base: number }> =>
  page.evaluate(() => {
    const host = document.querySelector("[data-kb-term]") as unknown as { __kbTerm: { buffer: { active: { viewportY: number; baseY: number } } } };
    const b = host.__kbTerm.buffer.active;
    return { y: b.viewportY, base: b.baseY };
  });

/** Wheel over the desktop terminal's screen, `rep` notches of `deltaY` (negative = up, into the history). */
export async function wheelOverTerm(page: Page, deltaY: number, rep = 1): Promise<void> {
  const s = (await page.locator(".xterm-screen").boundingBox())!;
  await page.mouse.move(s.x + s.width / 2, s.y + 40);
  for (let i = 0; i < rep; i += 1) {
    await page.mouse.wheel(0, deltaY);
    await page.waitForTimeout(40);
  }
}
