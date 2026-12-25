// The random id this browser names itself with to the daemon, on a terminal's ticket and on a take of its size, so
// that a window knows whether the size it finds was chosen here or in another browser (`gridOwner.ts`). It says
// nothing about who or where: it is compared with itself and admits to nothing. All tabs of a browser share it.

export const BROWSER_KEY = "kb-term-browser";
/** Compared case-insensitively on the wire (`terminal/grid_browser.rs`). */
export const BROWSER_HEADER = "X-Kb-Browser";

const SHAPE = /^[0-9a-z]{16}$/;
let own: string | null = null;

function mint(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => (b % 36).toString(36)).join("");
}

export function browserId(): string {
  if (own !== null) return own;
  try {
    const kept = window.localStorage.getItem(BROWSER_KEY);
    own = kept !== null && SHAPE.test(kept) ? kept : mint();
    if (own !== kept) window.localStorage.setItem(BROWSER_KEY, own);
  } catch {
    // Without storage the page is a browser of its own until it is loaded again.
    own ??= mint();
  }
  return own;
}

export function __resetBrowserId(): void {
  own = null;
}
