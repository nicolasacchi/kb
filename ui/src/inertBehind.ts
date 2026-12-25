// A layer drawn over a page owes the keyboard and the screen reader that the page behind it cannot be reached. For
// layers that are plain elements beside the page; a native `<dialog>` and the shared Sheet do this themselves.

/**
 * Makes every child of `shell` inert but the one that holds `layer` and those that match `live` (toasts: messages
 * drawn above every layer). Returns the undo. Call it before a focus is given back: an inert element takes none.
 */
export function inertBehind(layer: Element, shell: Element, live: string): () => void {
  const behind = [...shell.children].filter(
    (el) => !el.contains(layer) && !el.matches(live) && !el.hasAttribute("inert"),
  );
  for (const el of behind) el.setAttribute("inert", "");
  return () => {
    for (const el of behind) el.removeAttribute("inert");
  };
}
