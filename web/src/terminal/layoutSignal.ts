// FUTERMFIT — the reader changed the terminal page's layout by hand.
//
// A plain signal. The side panels announce from the reader's ACTION handlers
// only (the control that toggles the right panel, shrinks or expands it, the
// one that switches the left column between list and rail), never from an
// effect on the state those handlers set: a panel state that changes by
// itself (on mount, on a breakpoint, programmatically) is not the reader's
// gesture and must not reach the listener. The conversation reader announces
// once whenever the terminal has its own box again: it left full screen, was
// closed there, or came back from its collapsed bar; no grid was fitted while
// it held the box. The one listener is the desktop panel's
// automatic fit (`GridControls.tsx`), which lets the grid follow the window.
// No React state, no DOM attribute: nothing is remembered between announces.

/** Which part of the page the reader changed. */
export type LayoutCause = "right-panel" | "left-column" | "reader";

type Listener = (cause: LayoutCause) => void;

const listeners = new Set<Listener>();

/** Tell the listeners that the reader just changed the layout. Call it from the action handler itself. */
export function announceLayout(cause: LayoutCause): void {
  for (const listener of [...listeners]) listener(cause);
}

/** Hear every announce until the returned function is called. */
export function onLayout(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
