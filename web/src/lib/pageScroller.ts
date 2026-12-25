// The element that really scrolls: `section.view` in the app shell. The document itself never scrolls (the shell is
// exactly one viewport tall and clips), so anything that reads `window.scrollY` or listens for the window's scroll
// event sees a page that stands still at 0.

/** The scroller of the page on show, or null where there is none (a test without the shell, server rendering). */
export function pageScroller(): HTMLElement | null {
  return typeof document === "undefined" ? null : document.querySelector<HTMLElement>("#main > .view");
}

/** Where `el` starts in the page's scrolled content, however far the page is scrolled now. */
export function offsetInPage(el: Element, page: HTMLElement | null): number {
  const top = el.getBoundingClientRect().top;
  return page ? top - page.getBoundingClientRect().top + page.scrollTop : top + window.scrollY;
}
