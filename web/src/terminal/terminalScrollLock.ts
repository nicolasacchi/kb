// SCROLLPIN - the terminal route never scrolls the page.
//
// A ref-counted lock: while any terminal is mounted the scoping roots carry
// `data-kb-scrollpin`, and scrollpin.css turns that into `overflow: hidden;
// overscroll-behavior: none` (and the fixed-height column). The lock writes NO
// inline style, so it composes with the Sheet's own body lock (which restores
// the inline value it saw) in any order, and a StrictMode double mount or two
// split panels each hold one count on the same root.

export const SCROLLPIN_ATTR = "data-kb-scrollpin";

const counts = new WeakMap<HTMLElement, number>();

/**
 * Pin `root` (default: the document element) until the returned release runs.
 * Releasing twice is a no-op; the attribute leaves with the last release.
 */
export function acquireTerminalScrollLock(root?: HTMLElement): () => void {
  const el = root ?? document.documentElement;
  counts.set(el, (counts.get(el) ?? 0) + 1);
  el.setAttribute(SCROLLPIN_ATTR, "1");
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const n = (counts.get(el) ?? 1) - 1;
    if (n <= 0) {
      counts.delete(el);
      el.removeAttribute(SCROLLPIN_ATTR);
    } else {
      counts.set(el, n);
    }
  };
}

/** Holds the number of live locks on `root` (tests and diagnostics). */
export function scrollLockCount(root: HTMLElement): number {
  return counts.get(root) ?? 0;
}

/**
 * The routed view that scrolls the page content on the desktop shell
 * (`section.view` in the app's RailShell) is the real scroller: the document
 * itself never scrolls there, so it is pinned alongside the document element.
 */
export function acquireShellScrollLock(shell: HTMLElement): () => void {
  const releases = [acquireTerminalScrollLock()];
  const view = shell.closest<HTMLElement>(".view");
  if (view) releases.push(acquireTerminalScrollLock(view));
  return () => {
    for (const r of releases) r();
  };
}
