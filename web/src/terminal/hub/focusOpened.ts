// TERMUI — where focus goes after a row of the Terminals page opens its
// terminal. The row leaves with its page, so focus would fall to <body> and
// the next Tab would start from the top of the document. It is handed to the
// SAME terminal in the page that opens: its row in the terminal list, or its
// mark in the mini rail (whichever the left column shows). Nothing is taken
// from a reader who has already put focus somewhere, and nothing happens where
// the opened page has no such column (the phone). After a mouse or pen click the
// focus goes on from there into the terminal once it is live (`focusIntent.ts`);
// a terminal that never gets that far leaves it on the row or mark.

/** The opened page is a lazy route: its column may mount a moment after the row is gone. */
const WAIT_MS = 4000;

let cancel: (() => void) | null = null;

function entryOf(id: string): HTMLElement | null {
  for (const el of document.querySelectorAll<HTMLElement>("[data-switch-row], [data-rail-mark]")) {
    if (el.dataset.term === id) return el;
  }
  return null;
}

/** Call from the activation that opens terminal `id` in this tab. One wait at a time: a later call replaces it. */
export function focusOpenedTerminal(id: string): void {
  cancel?.();
  const settle = (): boolean => {
    const entry = entryOf(id);
    if (entry === null) return false;
    const active = document.activeElement;
    if (active === null || active === document.body) entry.focus();
    return true;
  };
  if (settle()) return;
  const observer = new MutationObserver(() => {
    if (settle()) stop();
  });
  const timer = window.setTimeout(() => stop(), WAIT_MS);
  const stop = (): void => {
    observer.disconnect();
    window.clearTimeout(timer);
    if (cancel === stop) cancel = null;
  };
  cancel = stop;
  observer.observe(document.body, { childList: true, subtree: true });
}
