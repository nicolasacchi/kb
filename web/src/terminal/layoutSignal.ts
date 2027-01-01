// FUTERMFIT — the terminal page's layout changed by a gesture of the reader's.
//
// A plain signal. The side panels announce from the reader's ACTION handlers
// (the control that toggles the right panel, shrinks or expands it, the one
// that changes the size of the left column), never from an effect on
// the state those handlers set: a panel state that is simply there on mount or
// after a breakpoint is not a gesture and must not reach the listener. The one
// other announcer is the rule that shrinks the side panels in a narrow window
// (`usePaneRoom.ts`): the reader resized the window or stepped the text size,
// and it says so once, before the page changes, however many panels move. The
// conversation reader announces
// once whenever the terminal has its own box again: it left full screen, was
// closed there, or came back from its collapsed bar; no grid was fitted while
// it held the box, and only its own terminal is told. Two terminals side by side
// announce when a pane is opened, closed or swapped and when the divider has come
// to rest (`split/`), AFTER the boxes have changed, and so does the edge of the left column ("left-edge",
// `hub/ColumnEdge.tsx`), which the terminal has followed all the way; and a text-size step in one, once
// its take was accepted, since the size is one for both. The one listener is the desktop
// panel's automatic fit (`GridControls.tsx`), one per terminal on the page, which
// lets the grid follow the window.
// No React state, no DOM attribute: nothing is remembered between announces.

/** Which part of the page the reader changed. */
export type LayoutCause = "right-panel" | "left-column" | "left-edge" | "reader" | "panes" | "text-size";

/** The cause, and the one terminal it is about (absent: every terminal on the page). */
type Told = [cause: LayoutCause, termId?: string];
type Listener = (...told: Told) => void;

const listeners = new Set<Listener>();

/**
 * Tell the listeners that the layout changes by the reader's gesture. Call it before the change is drawn;
 * "left-edge", "reader", "panes" and "text-size" are told after it, when the terminal already has the box it is to follow.
 */
export function announceLayout(...told: Told): void {
  for (const listener of [...listeners]) listener(...told);
}

/** Hear every announce until the returned function is called. */
export function onLayout(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
