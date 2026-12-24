// FUTERMPOLISH — keep the inline panel inside the window the reader can see.
//
// The inline view is sized to fit below the app bar (`terminal.css`), but it
// only fits if its bar sits just under the app bar. Opening the panel (Open
// terminal, a launch, Resume) and "Fit to window" scroll it there, so the grid a
// Fit measures is the grid on screen. Never called from a render or an event
// stream: only from an explicit open or click.
//
// The scrollers are moved directly. `scrollIntoView` lands on the same place, but
// Chromium also starts the next Tab from the element it was called on, and the
// first Tab of the page would skip everything before the panel.

export interface ScrollOptions {
  /** No animation (Fit measures straight after the scroll). */
  instant?: boolean;
}

/** Bring the panel's top, less its `scroll-margin-top`, to the top of every scroller it is in, as far as each can go. */
export function scrollPanelIntoView(el: HTMLElement | null, opts: ScrollOptions = {}): void {
  if (!el) return;
  const style = getComputedStyle(el);
  // It covers the window: no scroller moves it.
  if (style.position === "fixed") return;
  const reduced =
    typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const behavior: ScrollBehavior = opts.instant || reduced ? "auto" : "smooth";
  // Where the panel stands once the scrollers inside this one have arrived.
  let top = el.getBoundingClientRect().top - (parseFloat(style.getPropertyValue("scroll-margin-top")) || 0);
  for (let port = el.parentElement; port; port = port.parentElement) {
    const room = port.scrollHeight - port.clientHeight;
    if (room <= 0) continue;
    const page = port === document.scrollingElement;
    // `hidden` scrolls too when it is told to; `visible` and `clip` do not.
    if (!page && !/auto|scroll|hidden/.test(getComputedStyle(port).overflowY)) continue;
    const portTop = page ? 0 : port.getBoundingClientRect().top + port.clientTop;
    const to = Math.min(room, Math.max(0, port.scrollTop + top - portTop));
    const by = to - port.scrollTop;
    if (by === 0) continue;
    port.scrollTo({ top: to, behavior });
    top -= by;
  }
}
